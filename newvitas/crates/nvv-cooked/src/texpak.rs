//! The texture pack: every cooked texture (`textures/xx/<hash>.dds`) in a few big files,
//! `textures/textures.000`, `.001`, ... (up to 32 MiB each; a texture never straddles two)
//! with an index, `textures/textures.idx`, made by `nvv-texpak` after a cook.
//!
//! Why: opening a small file on the Vita's memory card is slow the first time its folder is
//! read. The Prospector Saloon's 99 textures (1.8 MiB) took most of a 9.2 s load, spread
//! over 80-odd folders (2026-11-29 log). The pack's parts are opened once and kept open;
//! a texture is a seek and a read.
//!
//! Index format (little endian): `NVTP`, version 1 (u32), entry count (u32), then the
//! entries sorted by key, each the key (u64: the name's 16 hex digits), part (u16), padding
//! (u16), offset in the part (u32), length (u32).
//!
//! Names are hashes of the source path, not of the content: a recooked texture keeps its
//! name, so the pack must be made again after every cook that writes textures, or the old
//! bytes are read. A name the pack lacks is read from its loose file.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// The `.000`... parts kept open by all packs together. The Vita refused opens (0x80010018, no
/// file handle left) while 51 parts could stand open, 16 a pack, beside the sounds, the music
/// and the log: a weapon's file "missing", people's textures read again in the frame
/// (2026-12-24). The parts asked for longest ago are closed for others.
const MAX_OPEN_PARTS: usize = 32;

/// Parts that stand open: whose ([`Pack::id`]), which, and the handle, the latest used last.
type OpenParts = Mutex<VecDeque<(u32, u16, Arc<File>)>>;
static OPEN_PARTS: OnceLock<Arc<OpenParts>> = OnceLock::new();
/// Files this near each other in a part are read in one go: 32 KiB take the card less than three
/// milliseconds, about what asking it again does [design; not measured on the device].
const GAP: u32 = 32 << 10;
/// The most read in one go (a longer file alone): what else waits for the card waits this long.
const RUN_BYTES: u32 = 512 << 10;

pub const INDEX: &str = "textures.idx";
pub const MAGIC: &[u8; 4] = b"NVTP";
pub const VERSION: u32 = 1;
/// The largest part: big files were cut off by the Vita's FTP (the voice pack, 2026-11-28).
pub const PART_BYTES: u64 = 32 << 20;
const ENTRY_BYTES: usize = 20;

pub fn part_name(part: u16) -> String {
    format!("textures.{part:03}")
}

/// A part of the pack whose files are `<stem>.000`, `<stem>.001`...
fn part_of(stem: &str, part: u16) -> String {
    format!("{stem}.{part:03}")
}

/// The key of any cooked file named by a hash (`0006c6bf3697a4d0.nvm`, `...nvk`): its 16 hex
/// digits, with any extension (each folder has its own pack, so extensions do not meet).
/// Not one that a stopped cook left half written (`<key>.<process>-<n>.part`): it went into the
/// pack in the place of the whole file, as it comes before it by name (2026-12-29).
pub fn key_of_any(name: &str) -> Option<u64> {
    let hex = name.get(..16)?;
    if name.len() > 16 && !name[16..].starts_with('.') || name.ends_with(".part") {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// The key of a cooked texture name (`4b34c6a9d087f701.dds`): its 16 hex digits.
pub fn key_of(name: &str) -> Option<u64> {
    let hex = name.get(..16)?;
    if name.len() > 16 && !name[16..].eq_ignore_ascii_case(".dds") {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: u64,
    pub part: u16,
    pub offset: u32,
    pub len: u32,
}

/// Set by a package made for the emulator ([`read_at`]).
pub static ONE_AT_A_TIME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Reads `buf` from `at` on, leaving the file's own place alone (`sceIoPread` on the Vita): one
/// open part serves every reader at once.
///
/// Except in a Vita3K up to 0.2.1-4207, whose `sceIoPread` sets the file's one place, reads and sets
/// it back with no lock around the three: two readers got each other's bytes, which `keep` then
/// kept (a cell read over and over behind a loading picture for 27 s, run92; and 10 and 25 s in
/// run80 and run76). A package for it reads one at a time ([`ONE_AT_A_TIME`]).
pub(crate) fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    static ALONE: Mutex<()> = Mutex::new(());
    let _alone = ONE_AT_A_TIME.load(Ordering::Relaxed).then(|| ALONE.lock().unwrap_or_else(|p| p.into_inner()));
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(file, buf, at);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(file, &mut buf[done..], at + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

/// Where each run of `entries` (as they lie in the parts) read in one go begins and ends.
pub fn runs(entries: &[Entry]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        if let Some(run) = out.last_mut() {
            let (a, b) = (entries[run.start], entries[i - 1]);
            let near = e.part == b.part && e.offset >= b.offset + b.len && e.offset - (b.offset + b.len) <= GAP;
            if near && e.offset + e.len - a.offset <= RUN_BYTES {
                run.end = i + 1;
                continue;
            }
        }
        out.push(i..i + 1);
    }
    out
}

/// Microseconds the readers of packs waited for a part to be open and for its bytes, all
/// threads' together.
pub static CARD_US: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// An open pack: its index in memory and a bounded LRU pool of open part file handles.
pub struct Pack {
    /// Its number in [`crate::keep`].
    id: u32,
    dir: PathBuf,
    /// The parts' and index's name (`textures`, `models`...), and whether any extension is a key.
    stem: String,
    any_ext: bool,
    entries: Vec<Entry>,
    /// Keys the layer played says are gone ([`crate::files`]), in order.
    gone: Vec<u64>,
    /// One past the last part's number, and how many parts there are.
    part_count: usize,
    parts: usize,
    /// All packs' ([`OPEN_PARTS`]).
    pool: Arc<OpenParts>,
    // Serialize cold opens only. A hit never waits on the card under the pool lock.
    opening: Mutex<()>,
}

impl Pack {
    /// The pack in `textures` (the cooked textures folder), if its index is there and sound.
    pub fn open(textures: &Path) -> Option<Pack> {
        Pack::open_stem(textures, "textures", false)
    }

    /// The pack of folder `dir` whose index is `<stem>.idx` (`any_ext`: every hash-named file).
    /// With mods as a layer, the two folders' indexes in one ([`over`]).
    pub fn open_stem(dir: &Path, stem: &str, any_ext: bool) -> Option<Pack> {
        let index = dir.join(format!("{stem}.idx"));
        let entries_of = |at: &Path| parse_index(&std::fs::read(at).ok()?);
        let last = |entries: &[Entry]| entries.iter().map(|e| e.part as usize + 1).max().unwrap_or(0);
        let base = entries_of(&crate::files::below(&index));
        let mut parts = base.as_deref().map_or(0, last);
        let (entries, gone) = if crate::files::layer_has(&index) {
            // One that does not read is no pack at all: never the plain game's in its place.
            let own = entries_of(&crate::files::at(&index))?;
            parts += last(&own);
            over(own, base.unwrap_or_default())
        } else {
            (base?, Vec::new())
        };
        let part_count = last(&entries);
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Some(Pack {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            dir: dir.to_path_buf(),
            stem: stem.to_string(),
            any_ext,
            entries,
            gone,
            part_count,
            parts,
            pool: OPEN_PARTS.get_or_init(Default::default).clone(),
            opening: Mutex::new(()),
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn parts(&self) -> usize {
        self.parts
    }

    /// Whether the mods played took the file away: it is not looked for loose either.
    pub fn is_gone(&self, name: &str) -> bool {
        !self.gone.is_empty() && key_of_any(name).is_some_and(|k| self.gone.binary_search(&k).is_ok())
    }

    pub fn entry(&self, name: &str) -> Option<Entry> {
        let key = if self.any_ext { key_of_any(name)? } else { key_of(name)? };
        self.find(key)
    }

    /// Whether the file is the mods' own ([`crate::files`]).
    pub fn of_mods(&self, name: &str) -> bool {
        self.entry(name).is_some_and(|e| e.part >= crate::files::LAYER_PARTS)
    }

    /// The bytes of all the files the mods bring, as they lie in the parts.
    pub fn mods_bytes(&self) -> usize {
        self.entries.iter().filter(|e| e.part >= crate::files::LAYER_PARTS).map(|e| e.len as usize).sum()
    }

    /// The entry of a key.
    pub fn find(&self, key: u64) -> Option<Entry> {
        self.entries.binary_search_by_key(&key, |e| e.key).ok().map(|i| self.entries[i])
    }

    /// The entries as they lie in the parts.
    pub fn in_order(&self) -> Vec<Entry> {
        let mut all = self.entries.clone();
        all.sort_by_key(|e| (e.part, e.offset));
        all
    }

    /// The texture's bytes, None when the pack lacks it or its part cannot be read.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let e = self.entry(name)?;
        self.read_entry(e)
    }

    /// Reads the raw bytes of an index entry.
    pub fn read_entry(&self, e: Entry) -> Option<Vec<u8>> {
        self.shared(e).map(Arc::unwrap_or_clone)
    }

    /// As [`Self::read_entry`], not copied when it is kept in memory (`crate::keep`).
    pub fn shared(&self, e: Entry) -> Option<Arc<Vec<u8>>> {
        crate::keep::get((self.id, e.key)).or_else(|| self.read_run(&[e])?.pop())
    }

    /// Whether the entry's bytes are kept in memory.
    pub fn kept(&self, e: Entry) -> bool {
        crate::keep::has((self.id, e.key))
    }

    /// A run of entries ([`runs`]) in one read, each kept if there is room for it.
    pub fn read_run(&self, run: &[Entry]) -> Option<Vec<Arc<Vec<u8>>>> {
        let out = self.read_once(run)?;
        for (e, b) in run.iter().zip(&out) {
            crate::keep::put((self.id, e.key), b);
        }
        Some(out)
    }

    /// As [`Self::read_run`], not kept: what is read once and stays on the GPU.
    pub fn read_once(&self, run: &[Entry]) -> Option<Vec<Arc<Vec<u8>>>> {
        let (a, b) = (run.first()?, run.last()?);
        let t = std::time::Instant::now();
        let file = self.part(a.part)?;
        CARD_US[0].fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
        let mut all = vec![0u8; (b.offset + b.len - a.offset) as usize];
        let t = std::time::Instant::now();
        read_at(&file, &mut all, a.offset as u64).ok()?;
        CARD_US[1].fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
        crate::keep::count_read(all.len());
        let out: Vec<Arc<Vec<u8>>> = match run {
            [_] => vec![Arc::new(all)],
            _ => run.iter().map(|e| Arc::new(all[(e.offset - a.offset) as usize..][..e.len as usize].to_vec())).collect(),
        };
        Some(out)
    }

    /// Reads what is not yet kept of `entries` into memory, in as few reads as their places
    /// allow, until `go` says no. False when it did.
    pub fn ahead(&self, mut entries: Vec<Entry>, go: &dyn Fn() -> bool) -> bool {
        entries.retain(|e| crate::keep::fits(e.len as usize) && !self.kept(*e));
        entries.sort_unstable_by_key(|e| (e.part, e.offset));
        entries.dedup();
        for run in runs(&entries) {
            if !go() {
                return false;
            }
            self.read_run(&entries[run]);
        }
        true
    }

    fn cached_part(&self, part: u16) -> Option<Arc<File>> {
        let mut pool = self.pool.lock().unwrap_or_else(|p| p.into_inner());
        let index = pool.iter().rposition(|(id, p, _)| *id == self.id && *p == part)?;
        let open = pool.remove(index)?;
        let file = open.2.clone();
        pool.push_back(open);
        Some(file)
    }

    fn part(&self, part: u16) -> Option<Arc<File>> {
        self.part_with(part, || {
            crate::keep::count_open();
            crate::files::open_beside(self.dir.join(part_of(&self.stem, part))).ok()
        })
    }

    /// Keep a single opener per pack. Recheck after acquiring the gate in case
    /// another worker just populated this entry. Drop evicted handles outside
    /// the lookup lock too: closing a file can also wait on the card.
    fn part_with(&self, part: u16, open: impl FnOnce() -> Option<File>) -> Option<Arc<File>> {
        if part as usize >= self.part_count {
            return None;
        }
        if let Some(hit) = self.cached_part(part) {
            return Some(hit);
        }
        let _opening = self.opening.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hit) = self.cached_part(part) {
            return Some(hit);
        }
        // The oldest is closed before another is opened, so that there is a handle for it.
        let evicted = {
            let mut pool = self.pool.lock().unwrap_or_else(|p| p.into_inner());
            if pool.len() >= MAX_OPEN_PARTS { pool.pop_front() } else { None }
        };
        drop(evicted);
        let file = Arc::new(open()?);
        let mut pool = self.pool.lock().unwrap_or_else(|p| p.into_inner());
        // Another pack may have opened one meanwhile.
        let evicted = if pool.len() >= MAX_OPEN_PARTS { pool.pop_front() } else { None };
        pool.push_back((self.id, part, file.clone()));
        drop(pool);
        drop(evicted);
        Some(file)
    }
}

/// Textures `names` read into memory for later, until `go` says no (then false).
pub fn ahead(cooked: &Path, names: &[String], go: &dyn Fn() -> bool) -> bool {
    pack(cooked).is_none_or(|p| p.ahead(names.iter().filter_map(|n| p.entry(n)).collect(), go))
}

/// A layer's entries over the plain game's: those of both by key, the layer's where both have
/// one, its parts numbered from [`crate::files::LAYER_PARTS`]; and the keys it says are gone (a
/// size of 0). Both come by key.
fn over(own: Vec<Entry>, base: Vec<Entry>) -> (Vec<Entry>, Vec<u64>) {
    let mut out = Vec::with_capacity(own.len() + base.len());
    let mut gone = Vec::new();
    let mut base = base.into_iter().peekable();
    for e in own {
        while let Some(b) = base.next_if(|b| b.key < e.key) {
            out.push(b);
        }
        base.next_if(|b| b.key == e.key);
        if e.len == 0 {
            gone.push(e.key);
        } else {
            out.push(Entry { part: e.part.saturating_add(crate::files::LAYER_PARTS), ..e });
        }
    }
    out.extend(base);
    (out, gone)
}

fn parse_index(b: &[u8]) -> Option<Vec<Entry>> {
    if b.len() < 12 || &b[0..4] != MAGIC || u32::from_le_bytes(b[4..8].try_into().ok()?) != VERSION {
        return None;
    }
    let n = u32::from_le_bytes(b[8..12].try_into().ok()?) as usize;
    let body = b.get(12..12 + n * ENTRY_BYTES)?;
    let entries: Vec<Entry> = body
        .chunks_exact(ENTRY_BYTES)
        .map(|c| Entry {
            key: u64::from_le_bytes(c[0..8].try_into().unwrap()),
            part: u16::from_le_bytes(c[8..10].try_into().unwrap()),
            offset: u32::from_le_bytes(c[12..16].try_into().unwrap()),
            len: u32::from_le_bytes(c[16..20].try_into().unwrap()),
        })
        .collect();
    entries.windows(2).all(|w| w[0].key < w[1].key).then_some(entries)
}

// Adapt the per-pack lazy initialization from the donor's
// vita/nvv-game/src/cell_scene.rs (Assets). Cache missing indexes as before.
// A slow index read blocks only readers of the same directory.
type PackCache = OnceLock<Mutex<HashMap<PathBuf, Arc<OnceLock<Option<Arc<Pack>>>>>>>;
static PACKS: PackCache = OnceLock::new();
static FOLDER_PACKS: PackCache = OnceLock::new();

fn cached_pack(cache: &PackCache, dir: &Path, open: impl FnOnce() -> Option<Pack>) -> Option<Arc<Pack>> {
    let slot = {
        let mut map = cache.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
        match map.get(dir) {
            Some(slot) => slot.clone(),
            None => map.entry(dir.to_owned()).or_default().clone(),
        }
    };
    slot.get_or_init(|| open().map(Arc::new)).clone()
}

/// The pack of a cooked folder, opened once per process (None when it has none).
pub fn pack(cooked: &Path) -> Option<Arc<Pack>> {
    cached_pack(&PACKS, cooked, || Pack::open(&cooked.join(crate::TEXTURE_DIR)))
}

/// A file of a packed actor folder (`actors/models`, `anims`, `parts`): from the folder's pack,
/// else its loose file.
pub fn read_actor_file(cooked: &Path, sub: &str, name: &str) -> Option<Vec<u8>> {
    if let Some(b) = prefetched(sub, name) {
        return Some(b);
    }
    let dir = cooked.join(crate::actors::ACTOR_DIR).join(sub);
    let pack = cached_pack(&FOLDER_PACKS, &dir, || Pack::open_stem(&cooked.join(PACK_DIR), sub, true));
    if let Some(b) = pack.as_ref().and_then(|p| p.read(name)) {
        return Some(b);
    }
    if pack.is_some_and(|p| p.is_gone(name)) {
        return None;
    }
    crate::files::read(dir.join(name)).ok()
}

/// Whether a cook has file `name` of a packed actor folder, loose or in its pack.
pub fn has_actor_file(cooked: &Path, sub: &str, name: &str) -> bool {
    let dir = cooked.join(crate::actors::ACTOR_DIR).join(sub);
    let pack = cached_pack(&FOLDER_PACKS, &dir, || Pack::open_stem(&cooked.join(PACK_DIR), sub, true));
    pack.is_some_and(|p| p.entry(name).is_some()) || crate::files::metadata(dir.join(name)).is_ok()
}

/// Files read ahead on a worker (`prefetch`), by folder (`models`, `anims`, `parts`,
/// `textures`) and name: a reader on the main thread then finds them in memory instead of
/// waiting on the card (a weapon's change held the frame 2.9 s, device 2026-12-01).
static PREFETCHED: OnceLock<Mutex<HashMap<(String, String), Arc<Vec<u8>>>>> = OnceLock::new();
static PREFETCH_GEN: AtomicU64 = AtomicU64::new(0);

fn prefetched(sub: &str, name: &str) -> Option<Vec<u8>> {
    let all = PREFETCHED.get_or_init(Default::default);
    let key = (sub.to_string(), name.to_string());
    let bytes = all.lock().unwrap_or_else(|p| p.into_inner()).get(&key).cloned()?;
    // The generation can be cleared now, even while copying a large model.
    Some(Arc::unwrap_or_clone(bytes))
}

/// A texture read ahead, if it was.
pub fn prefetched_texture(name: &str) -> Option<Vec<u8>> {
    prefetched(crate::TEXTURE_DIR, name)
}

/// Starts a new prefetch generation, clearing any stale prefetched bytes from previous requests.
pub fn begin_prefetch() -> u64 {
    let all = PREFETCHED.get_or_init(Default::default);
    let mut g = all.lock().unwrap_or_else(|p| p.into_inner());
    g.clear();
    PREFETCH_GEN.fetch_add(1, Ordering::AcqRel) + 1
}

/// Current prefetch generation (used by workers to stop early if superseded).
pub fn prefetch_generation() -> u64 {
    PREFETCH_GEN.load(Ordering::Acquire)
}

/// Reads `name` of `sub` (an actor folder, or `textures`) into memory for generation `gen`.
/// Ignores stale writes if a newer generation has already started or been cleared.
pub fn prefetch_gen(cooked: &Path, sub: &str, name: &str, gen: u64) -> bool {
    if PREFETCH_GEN.load(Ordering::Acquire) != gen {
        return false;
    }
    let key = (sub.to_string(), name.to_string());
    if PREFETCHED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner()).contains_key(&key) {
        return true;
    }
    let bytes = if sub == crate::TEXTURE_DIR { crate::read_texture(cooked, name) } else { read_actor_file(cooked, sub, name) };
    let Some(b) = bytes else { return false };
    let mut g = PREFETCHED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    if PREFETCH_GEN.load(Ordering::Acquire) != gen {
        return false;
    }
    g.insert(key, Arc::new(b));
    true
}

/// Reads `name` of `sub` (an actor folder, or `textures`) into memory for a later read on
/// another thread. True when it is there now.
pub fn prefetch(cooked: &Path, sub: &str, name: &str) -> bool {
    prefetch_gen(cooked, sub, name, PREFETCH_GEN.load(Ordering::Acquire))
}

/// Drops what was read ahead (once its reader is done with it) and invalidates any in-flight workers.
pub fn clear_prefetched() {
    let mut g = PREFETCHED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    PREFETCH_GEN.fetch_add(1, Ordering::AcqRel);
    g.clear();
}

/// Where the actor folders' packs are kept (`cooked/packs`).
pub const PACK_DIR: &str = "packs";

/// The actor folders that are packed.
pub const ACTOR_FOLDERS: [&str; 3] = ["models", "anims", "parts"];

/// What `nvv-texpak` made.
#[derive(Debug, Default)]
pub struct Made {
    pub textures: usize,
    pub bytes: u64,
    pub parts: usize,
    /// Parts written (the others were already the same and were left untouched, so a copy
    /// that skips unchanged files skips them).
    pub written: usize,
    /// Packed loose hash files removed after the pack index was written.
    pub cleaned: usize,
}

fn evict_cached_pack(dir: &Path) {
    if let Some(all) = PACKS.get() {
        all.lock().unwrap_or_else(|p| p.into_inner()).remove(dir);
    }
    if let Some(all) = FOLDER_PACKS.get() {
        all.lock().unwrap_or_else(|p| p.into_inner()).remove(dir);
    }
}

/// Packs the loose textures under `cooked/textures` into parts and an index beside them,
/// merging any entries already in `textures.idx` (loose files override matching keys).
/// Keeps loose files; call [`write_clean`] with `clean_loose = true` to remove packed copies.
pub fn write(cooked: &Path) -> io::Result<Made> {
    write_clean(cooked, false)
}

/// The textures drawn with the alpha test ([`crate::lists::CUTOUTS`]), by key.
pub fn cutouts(cooked: &Path) -> std::collections::HashSet<u64> {
    let list = crate::files::read_to_string(cooked.join(crate::lists::CUTOUTS)).unwrap_or_default();
    list.lines().filter_map(|l| u64::from_str_radix(l.split(' ').next()?, 16).ok()).collect()
}

/// As [`write`], removing the packed loose `textures/xx/<hash>.dds` files (and empty shard
/// folders) once `textures.idx` is verified on disk when `clean_loose` is true.
pub fn write_clean(cooked: &Path, clean_loose: bool) -> io::Result<Made> {
    evict_cached_pack(cooked);
    let tex = cooked.join(crate::TEXTURE_DIR);
    let mut files: Vec<(u64, PathBuf, u64)> = Vec::new();
    let mut shards: Vec<PathBuf> = Vec::new();
    if tex.is_dir() {
        for shard in std::fs::read_dir(&tex)?.flatten() {
            if !shard.path().is_dir() {
                continue;
            }
            shards.push(shard.path());
            for f in std::fs::read_dir(shard.path())?.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                if let Some(k) = key_of(&name) {
                    files.push((k, f.path(), f.metadata()?.len()));
                }
            }
        }
    }
    let wanted = crate::wanted::read(cooked);
    // The pictures with clear parts that shape what shows: their smaller levels keep them.
    let cutouts = cutouts(cooked);
    let stored = |key: u64, b: &[u8]| {
        // By the whole picture's share, before it is made smaller.
        let kept = cutouts.contains(&key).then(|| crate::thin::keep(b)).flatten();
        let small = wanted.get(&key).and_then(|&side| crate::wanted::shrink(kept.as_deref().unwrap_or(b), side)).or(kept);
        let of = small.as_deref().unwrap_or(b);
        match crate::gputex::prepare(of) {
            std::borrow::Cow::Owned(s) => Some(s),
            std::borrow::Cow::Borrowed(_) => small,
        }
    };
    let made = write_files(&tex, "textures", false, files, clean_loose, &place_order(cooked), Some(&stored))?;
    if clean_loose {
        for shard in shards {
            // `remove_dir` succeeds only when the shard folder is empty.
            let _ = std::fs::remove_dir(&shard);
        }
    }
    evict_cached_pack(cooked);
    Ok(made)
}

/// Packs the hash-named files of one flat folder (`actors/models`: 9,777 files; opening one
/// on the Vita's card took up to 3 s, the folder searched name by name, 2026-11-30 log) into
/// `<stem>.000`... and `<stem>.idx` in `out`, a folder of their own (opened among thousands of
/// files, a part would take as long as one of them). Keeps loose files; see [`write_folder_clean`].
pub fn write_folder(dir: &Path, out: &Path, stem: &str) -> io::Result<Made> {
    write_folder_clean(dir, out, stem, false)
}

/// As [`write_folder`], merging with any existing `<stem>.idx` in `out` and removing packed
/// loose hash-named files in `dir` when `clean_loose` is true (non-hash files are untouched).
pub fn write_folder_clean(dir: &Path, out: &Path, stem: &str, clean_loose: bool) -> io::Result<Made> {
    write_folder_as(dir, out, stem, clean_loose, None)
}

/// As [`write_folder_clean`], each file stored as `convert` makes it (None: as it is).
pub fn write_folder_as(dir: &Path, out: &Path, stem: &str, clean_loose: bool, convert: Option<Convert>) -> io::Result<Made> {
    evict_cached_pack(dir);
    let mut files: Vec<(u64, PathBuf, u64)> = Vec::new();
    if dir.is_dir() {
        for f in std::fs::read_dir(dir)?.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!("{stem}.")) {
                continue;
            }
            if let Some(k) = key_of_any(&name) {
                files.push((k, f.path(), f.metadata()?.len()));
            }
        }
    }
    std::fs::create_dir_all(out)?;
    let made = write_files(out, stem, true, files, clean_loose, &HashMap::new(), convert)?;
    evict_cached_pack(dir);
    Ok(made)
}

/// Where each texture goes in the pack: in the order a walk over the world needs them (the
/// cells along a Z-curve, worldspace by worldspace, then the distant squares, then the
/// interiors), so that what a cell needs lies together. In the order of their hashes a cell's
/// textures were spread over every part, and each part opened costs the Vita some 57 ms.
/// A texture no cell names is left out (it goes last).
pub fn place_order(cooked: &Path) -> HashMap<u64, u32> {
    use crate::worldpak;
    let mut order = HashMap::new();
    let mut take = |cell: &[u8]| {
        for name in crate::CookedCell::texture_names(cell).unwrap_or_default() {
            if let Some(k) = key_of(&name) {
                let next = order.len() as u32;
                order.entry(k).or_insert(next);
            }
        }
    };
    // From the world pack as it lies; collision and navmeshes are no cells and name none.
    match worldpak::pack(cooked) {
        Some(p) => p.in_order().into_iter().filter_map(|e| p.read_entry(e)).for_each(|b| take(&b)),
        None => worldpak::loose_cells(cooked).iter().filter_map(|p| std::fs::read(p).ok()).for_each(|b| take(&b)),
    }
    order
}

/// `000DA726_-18_0` → the worldspace and the grid.
pub(crate) fn parse_grid(stem: &str) -> Option<(u32, (i32, i32))> {
    let mut p = stem.split('_');
    let world = u32::from_str_radix(p.next()?, 16).ok()?;
    let grid = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
    p.next().is_none().then_some((world, grid))
}

/// A cell's place on the Z-curve: neighbours are mostly close to each other on it.
pub(crate) fn z_curve(x: i32, y: i32) -> u64 {
    let spread = |v: i32| (0..16).fold(0u64, |a, b| a | ((v as i64 + 32768) as u64 >> b & 1) << (2 * b));
    spread(x) | spread(y) << 1
}

enum Source {
    Loose(PathBuf, u64),
    Packed(Entry),
}

/// What the file of a key is stored as in a pack (None: as it is).
pub type Convert<'a> = &'a (dyn Fn(u64, &[u8]) -> Option<Vec<u8>> + Sync);

/// Packs `loose_files` (key, path, length) and what the pack has already, in `order` (the rest
/// after it, as it lay), each stored as `convert` makes it. A loose file that replaces one of
/// the pack's takes its place, when the pack keeps files it does not replace: a recook of one
/// kind (the collision alone) keeps each beside its place's other files.
/// The plain game's cook under the mods being packed (`nvv-texpak` for `nvv-cooker`).
pub const UNDER_ENV: &str = "NVV_PACK_UNDER";

pub(crate) fn write_files(out: &Path, stem: &str, any_ext: bool, mut loose_files: Vec<(u64, PathBuf, u64)>, clean_loose: bool, order: &HashMap<u64, u32>, convert: Option<Convert>) -> io::Result<Made> {
    let out = out.to_path_buf();
    loose_files.sort_by_key(|f| f.0);
    loose_files.dedup_by_key(|f| f.0);
    let old_pack = Pack::open_stem(&out, stem, any_ext);
    let old_parts = old_pack.as_ref().map_or(0, |p| p.parts());
    let loose_keys: HashMap<u64, (PathBuf, u64)> = loose_files.iter().map(|(k, p, l)| (*k, (p.clone(), *l))).collect();
    let mut items: Vec<(u64, Source)> = loose_files.iter().map(|(k, p, l)| (*k, Source::Loose(p.clone(), *l))).collect();
    if let Some(old) = &old_pack {
        for &e in &old.entries {
            if !loose_keys.contains_key(&e.key) {
                items.push((e.key, Source::Packed(e)));
            }
        }
    }
    let lay: HashMap<u64, usize> = old_pack.iter().flat_map(|p| p.in_order()).enumerate().map(|(i, e)| (e.key, i)).collect();
    let partial = old_pack.as_ref().is_some_and(|p| p.entries.iter().any(|e| !loose_keys.contains_key(&e.key)));
    let first = |k: &u64| if partial && lay.contains_key(k) { u32::MAX } else { order.get(k).copied().unwrap_or(u32::MAX) };
    items.sort_by_key(|(k, _)| (first(k), lay.get(k).copied().unwrap_or(usize::MAX), *k));

    // Packing mods over the plain game's cook: what it has just so is left out.
    let under = std::env::var_os(UNDER_ENV).and_then(|b| Pack::open_stem(&PathBuf::from(b).join(out.file_name()?), stem, any_ext));
    let there = |key: u64, b: &[u8]| {
        let e = under.as_ref().and_then(|u| u.entries.binary_search_by_key(&key, |e| e.key).ok().map(|i| u.entries[i]));
        e.is_some_and(|e| e.len as usize == b.len()) && under.as_ref().zip(e).and_then(|(u, e)| u.read_entry(e)).is_some_and(|was| was == b)
    };
    let mut to = Writer::new(&out, stem);
    let load = |(key, src): &(u64, Source)| -> io::Result<Option<Vec<u8>>> {
        let b = match src {
            Source::Loose(path, expected) => {
                let b = std::fs::read(path)?;
                if b.len() as u64 != *expected {
                    return Err(io::Error::other(format!("{} changed while packing", path.display())));
                }
                b
            }
            Source::Packed(e) => old_pack
                .as_ref()
                .and_then(|p| p.read_entry(*e))
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, format!("cannot read entry {key:016x} from existing {stem} pack")))?,
        };
        let b = convert.and_then(|c| c(*key, &b)).unwrap_or(b);
        Ok((!there(*key, &b)).then_some(b))
    };
    // Read and converted many at once, put in one after the other.
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    for group in items.chunks(threads * 16) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let loaded: Vec<OnceLock<io::Result<Option<Vec<u8>>>>> = group.iter().map(|_| OnceLock::new()).collect();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    while let Some((item, slot)) = {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        group.get(i).zip(loaded.get(i))
                    } {
                        let _ = slot.set(load(item));
                    }
                });
            }
        });
        for ((key, _), bytes) in group.iter().zip(loaded) {
            let Some(bytes) = bytes.into_inner().expect("every file of the group was loaded")? else { continue };
            to.put(*key, &bytes)?;
        }
    }
    // Close all open handles to old part files before renaming staged `.new` files on Windows.
    drop(old_pack);
    let mut made = to.finish(old_parts)?;

    if clean_loose && !loose_files.is_empty() {
        let verified = Pack::open_stem(&out, stem, any_ext).is_some_and(|p| p.len() == made.textures);
        if verified {
            // Many at once: one after the other they took as long as the packing.
            let gone = std::sync::atomic::AtomicUsize::new(0);
            std::thread::scope(|s| {
                for some in loose_files.chunks(loose_files.len().div_ceil(threads)) {
                    s.spawn(|| gone.fetch_add(some.iter().filter(|f| std::fs::remove_file(&f.1).is_ok()).count(), Ordering::Relaxed));
                }
            });
            made.cleaned = gone.into_inner();
        }
    }
    Ok(made)
}

/// A pack being written: its parts beside the old ones, all put in their places at the end.
struct Writer {
    out: PathBuf,
    stem: String,
    part: u16,
    buf: Vec<u8>,
    entries: Vec<Entry>,
    staged: Vec<(u16, PathBuf)>,
    made: Made,
}

impl Writer {
    fn new(out: &Path, stem: &str) -> Writer {
        Writer { out: out.to_path_buf(), stem: stem.to_string(), part: 0, buf: Vec::with_capacity(PART_BYTES as usize), entries: Vec::new(), staged: Vec::new(), made: Made::default() }
    }

    fn stage(&mut self) -> io::Result<()> {
        if let Some(p) = stage_part(&self.out, &self.stem, self.part, &self.buf)? {
            self.staged.push((self.part, p));
            self.made.written += 1;
        }
        Ok(())
    }

    fn put(&mut self, key: u64, bytes: &[u8]) -> io::Result<()> {
        if !self.buf.is_empty() && self.buf.len() as u64 + bytes.len() as u64 > PART_BYTES {
            self.stage()?;
            self.part += 1;
            self.buf.clear();
        }
        self.entries.push(Entry { key, part: self.part, offset: self.buf.len() as u32, len: bytes.len() as u32 });
        self.made.bytes += bytes.len() as u64;
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// The parts and their index in the place of the pack there was, of `old_parts` parts.
    fn finish(mut self, old_parts: usize) -> io::Result<Made> {
        if !self.buf.is_empty() {
            self.stage()?;
            self.made.parts = self.part as usize + 1;
        }
        self.made.textures = self.entries.len();
        let Writer { out, stem, mut entries, staged, made, .. } = self;
        for (p, tmp) in staged {
            let dst = out.join(part_of(&stem, p));
            if dst.exists() {
                let _ = std::fs::remove_file(&dst);
            }
            std::fs::rename(&tmp, &dst)?;
        }
        for stale in made.parts..old_parts {
            let _ = std::fs::remove_file(out.join(part_of(&stem, stale as u16)));
        }
        // The index last (by key, whatever the files' order), renamed into place whole.
        entries.sort_by_key(|e| e.key);
        let mut idx: Vec<u8> = Vec::with_capacity(12 + entries.len() * ENTRY_BYTES);
        idx.extend_from_slice(MAGIC);
        idx.extend_from_slice(&VERSION.to_le_bytes());
        idx.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for e in &entries {
            idx.extend_from_slice(&e.key.to_le_bytes());
            idx.extend_from_slice(&e.part.to_le_bytes());
            idx.extend_from_slice(&0u16.to_le_bytes());
            idx.extend_from_slice(&e.offset.to_le_bytes());
            idx.extend_from_slice(&e.len.to_le_bytes());
        }
        let idx_dst = out.join(format!("{stem}.idx"));
        // One that stays the same keeps its time too: the copying to the card goes by it, and `lying::made_of`.
        if std::fs::read(&idx_dst).is_ok_and(|was| was == idx) {
            return Ok(made);
        }
        let tmp = out.join(format!("{stem}.idx.tmp"));
        std::fs::File::create(&tmp)?.write_all(&idx)?;
        if idx_dst.exists() {
            let _ = std::fs::remove_file(&idx_dst);
        }
        std::fs::rename(&tmp, &idx_dst)?;
        Ok(made)
    }
}

/// Writes the pack `<stem>` in `out` anew, of `files` (key, bytes) as they come.
pub fn write_new(out: &Path, stem: &str, files: &mut dyn Iterator<Item = (u64, Vec<u8>)>) -> io::Result<Made> {
    std::fs::create_dir_all(out)?;
    let old_parts = Pack::open_stem(out, stem, true).map_or(0, |p| p.parts());
    let mut to = Writer::new(out, stem);
    for (key, bytes) in files {
        to.put(key, &bytes)?;
    }
    to.finish(old_parts)
}

/// Stages a part into `<stem>.<part:03>.new` unless the existing part already has identical bytes.
fn stage_part(out: &Path, stem: &str, part: u16, bytes: &[u8]) -> io::Result<Option<PathBuf>> {
    let path = out.join(part_of(stem, part));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) && std::fs::read(&path)? == bytes {
        return Ok(None);
    }
    let tmp = out.join(format!("{}.new", part_of(stem, part)));
    std::fs::write(&tmp, bytes)?;
    Ok(Some(tmp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cells_textures_lie_together() {
        let dir = std::env::temp_dir().join(format!("nvv_placepak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Each cell names the hashes another order would keep apart.
        let name = |k: u64| format!("{k:016x}.dds");
        for (grid, keys) in [((-1, 0), [9u64, 1]), ((0, 0), [5, 2])] {
            let cell = crate::CookedCell { world: 7, grid, textures: keys.iter().map(|k| name(*k)).collect(), ..Default::default() };
            let p = crate::cell_path(&dir, crate::EXTERIOR_DIR, 7, grid);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, cell.to_packed().unwrap()).unwrap();
            assert_eq!(crate::CookedCell::texture_names(&std::fs::read(&p).unwrap()).unwrap(), cell.textures);
        }
        for k in [1u64, 2, 3, 5, 9] {
            let p = crate::texture_path(&dir, &name(k));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, [k as u8; 4]).unwrap();
        }
        write(&dir).unwrap();
        let pack = Pack::open(&dir.join(crate::TEXTURE_DIR)).unwrap();
        let mut by_place: Vec<(u32, u64)> = pack.entries.iter().map(|e| (e.offset, e.key)).collect();
        by_place.sort();
        assert_eq!(by_place.iter().map(|e| e.1).collect::<Vec<_>>(), [9, 1, 5, 2, 3]);
        assert_eq!(pack.read(&name(5)), Some(vec![5; 4]));
        // Packed again from the pack itself: nothing to write.
        assert_eq!(write(&dir).unwrap().written, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_packs_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("nvv_folderpak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let models = dir.join("actors").join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("0006c6bf3697a4d0.nvm"), b"first").unwrap();
        std::fs::write(models.join("ffffffffffffff01.nvm"), b"second one").unwrap();
        std::fs::write(models.join("face_custom_1"), b"not packed").unwrap();
        // What a stopped cook left half written.
        std::fs::write(models.join("0006c6bf3697a4d0.1234-5.part"), b"").unwrap();
        std::fs::write(models.join("00000000000000aa.1234-6.part"), b"ha").unwrap();
        let packs = dir.join(PACK_DIR);
        let made = write_folder(&models, &packs, "models").unwrap();
        assert_eq!((made.textures, made.parts), (2, 1));
        // Packing again skips the parts that are the same.
        assert_eq!(write_folder(&models, &packs, "models").unwrap().written, 0);
        // Read from the pack even with the loose file gone; a name it lacks from its file.
        std::fs::remove_file(models.join("0006c6bf3697a4d0.nvm")).unwrap();
        assert_eq!(read_actor_file(&dir, "models", "0006c6bf3697a4d0.nvm").as_deref(), Some(&b"first"[..]));
        assert_eq!(read_actor_file(&dir, "models", "ffffffffffffff01.nvm").as_deref(), Some(&b"second one"[..]));
        assert_eq!(read_actor_file(&dir, "models", "face_custom_1").as_deref(), Some(&b"not packed"[..]));
        assert!(read_actor_file(&dir, "models", "0000000000000001.nvm").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packs_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("nvv_texpak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let names = ["4b34c6a9d087f701.dds", "00000000000000aa.dds", "ffffffffffffff01.dds"];
        for (i, n) in names.iter().enumerate() {
            let p = crate::texture_path(&dir, n);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![i as u8 + 1; 100 + i * 37]).unwrap();
        }
        let made = write(&dir).unwrap();
        assert_eq!((made.textures, made.parts, made.written), (3, 1, 1));
        // Unchanged: the part and the index are left as they were.
        let idx = dir.join(crate::TEXTURE_DIR).join(INDEX);
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&idx).unwrap().set_modified(old).unwrap();
        assert_eq!(write(&dir).unwrap().written, 0);
        assert_eq!(std::fs::metadata(&idx).unwrap().modified().unwrap(), old);
        let pack = Pack::open(&dir.join(crate::TEXTURE_DIR)).unwrap();
        for (i, n) in names.iter().enumerate() {
            assert_eq!(pack.read(n).unwrap(), vec![i as u8 + 1; 100 + i * 37]);
        }
        assert!(pack.read("0123456789abcdef.dds").is_none());
        assert!(pack.read("notahash.dds").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys() {
        assert_eq!(key_of("4b34c6a9d087f701.dds"), Some(0x4b34c6a9d087f701));
        assert_eq!(key_of("4b34c6a9d087f701"), Some(0x4b34c6a9d087f701));
        assert_eq!(key_of("4b34c6a9d087f701.png"), None);
        assert_eq!(key_of("short.dds"), None);
    }

    #[test]
    fn clean_and_incremental_merge_preserves_packed_entries() {
        let dir = std::env::temp_dir().join(format!("nvv_texpak_merge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = "0000000000000001.dds";
        let b = "0000000000000002.dds";
        let c = "0000000000000003.dds";
        for (name, data) in [(a, b"alpha".as_slice()), (b, b"bravo".as_slice())] {
            let p = crate::texture_path(&dir, name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, data).unwrap();
        }
        let m1 = write_clean(&dir, true).unwrap();
        assert_eq!((m1.textures, m1.cleaned), (2, 2));
        assert!(!crate::texture_path(&dir, a).exists());
        assert!(!crate::texture_path(&dir, b).exists());

        // Incremental recook: update `b` and add `c`, while `a` exists only in the pack.
        for (name, data) in [(b, b"BRAVO_V2".as_slice()), (c, b"charlie".as_slice())] {
            let p = crate::texture_path(&dir, name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, data).unwrap();
        }
        let m2 = write_clean(&dir, true).unwrap();
        assert_eq!((m2.textures, m2.cleaned), (3, 2));
        assert!(!crate::texture_path(&dir, b).exists());
        assert!(!crate::texture_path(&dir, c).exists());
        let pack = Pack::open(&dir.join(crate::TEXTURE_DIR)).unwrap();
        assert_eq!(pack.read(a).as_deref(), Some(&b"alpha"[..]));
        assert_eq!(pack.read(b).as_deref(), Some(&b"BRAVO_V2"[..]));
        assert_eq!(pack.read(c).as_deref(), Some(&b"charlie"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn independent_indexes_initialize_without_holding_the_directory_map() {
        let cache = PackCache::new();
        let a = Path::new("anims");
        let b = Path::new("models");
        assert!(cached_pack(&cache, a, || {
            assert!(cache.get().unwrap().try_lock().is_ok());
            assert!(cached_pack(&cache, b, || None).is_none());
            None
        }).is_none());
        for path in [a, b] {
            assert!(cached_pack(&cache, path, || panic!("negative entry was not kept")).is_none());
        }
    }

    #[test]
    fn cold_part_open_does_not_block_a_hit_or_duplicate_an_open() {
        let pack = Pack {
            id: 0, dir: PathBuf::new(), stem: String::new(), any_ext: false,
            entries: Vec::new(), gone: Vec::new(), part_count: 2, parts: 2,
            pool: Default::default(), opening: Mutex::new(()),
        };
        let open = || File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).ok();
        assert!(pack.part_with(2, || panic!("bad part")).is_none());
        assert!(pack.part_with(1, || None).is_none());
        let hot = pack.part_with(0, open).unwrap();
        std::thread::scope(|scope| {
            let (entered, wait) = std::sync::mpsc::channel();
            let (release, paused) = std::sync::mpsc::channel();
            let pack = &pack;
            let cold = scope.spawn(move || pack.part_with(1, || {
                entered.send(()).unwrap();
                paused.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                open()
            }).unwrap());
            wait.recv().unwrap();
            assert!(pack.pool.try_lock().is_ok());
            let same = scope.spawn(|| pack.part_with(1, || panic!("duplicate open")).unwrap());
            assert!(Arc::ptr_eq(&hot, &pack.part_with(0, || panic!("hot miss")).unwrap()));
            release.send(()).unwrap();
            assert!(Arc::ptr_eq(&cold.join().unwrap(), &same.join().unwrap()));
        });
    }

    #[test]
    fn multipart_pack_caps_open_handles_and_reads_concurrently() {
        let dir = std::env::temp_dir().join(format!("nvv_texpak_pool_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join(crate::TEXTURE_DIR);
        std::fs::create_dir_all(&tex_dir).unwrap();

        let num_parts: u16 = (MAX_OPEN_PARTS as u16) + 5;
        let mut idx: Vec<u8> = Vec::new();
        idx.extend_from_slice(MAGIC);
        idx.extend_from_slice(&VERSION.to_le_bytes());
        idx.extend_from_slice(&(num_parts as u32).to_le_bytes());

        let mut expected: Vec<(String, Vec<u8>)> = Vec::new();
        for p in 0..num_parts {
            let payload = vec![(p as u8).wrapping_mul(17).wrapping_add(3); 32 + p as usize];
            std::fs::write(tex_dir.join(part_name(p)), &payload).unwrap();
            let key = 0x1000_0000_0000_0001u64 + p as u64;
            idx.extend_from_slice(&key.to_le_bytes());
            idx.extend_from_slice(&p.to_le_bytes());
            idx.extend_from_slice(&0u16.to_le_bytes());
            idx.extend_from_slice(&0u32.to_le_bytes());
            idx.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            expected.push((format!("{key:016x}.dds"), payload));
        }
        std::fs::write(tex_dir.join(INDEX), &idx).unwrap();

        let pack = Arc::new(Pack::open(&tex_dir).unwrap());
        assert_eq!(pack.parts(), num_parts as usize);
        std::thread::scope(|s| {
            for _ in 0..4 {
                let pack = pack.clone();
                let exp = &expected;
                s.spawn(move || {
                    for (name, payload) in exp {
                        assert_eq!(pack.read(name).as_deref(), Some(payload.as_slice()));
                    }
                });
            }
        });
        assert!(pack.pool.lock().unwrap().len() <= MAX_OPEN_PARTS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn neighbours_are_read_in_one_go() {
        let e = |part, offset, len| Entry { key: offset as u64 + ((part as u64) << 32), part, offset, len };
        let all = [
            e(0, 0, 100),
            e(0, 100, 50),
            e(0, 150 + GAP, 10),         // a gap as large as may be
            e(0, 161 + 2 * GAP, 10),     // one byte more
            e(1, 171 + 2 * GAP, 10),     // another part
            e(1, 1 << 20, RUN_BYTES),
            e(1, (1 << 20) + RUN_BYTES, 1), // over the most
        ];
        assert_eq!(runs(&all), [0..3, 3..4, 4..5, 5..6, 6..7]);
        assert!(runs(&[]).is_empty());
    }

    #[test]
    fn stale_prefetch_generation_does_not_overwrite_newer_generation() {
        let dir = std::env::temp_dir().join(format!("nvv_prefetch_gen_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let models = dir.join("actors").join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("stale_model.nvm"), b"old").unwrap();

        let old_gen = begin_prefetch();
        let new_gen = begin_prefetch();
        assert_ne!(old_gen, new_gen);
        assert!(!prefetch_gen(&dir, "models", "stale_model.nvm", old_gen));
        assert!(prefetched("models", "stale_model.nvm").is_none());
        clear_prefetched();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
