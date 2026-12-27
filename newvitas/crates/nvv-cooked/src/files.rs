// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Where a file of the cooked folder lies on the card. Mods are a layer over the plain game's
//! cooked folder: `mods/<name>` holds only what differs, under the same names. The
//! game asks for every cooked file by its path in the folder it plays (the layer's), and the
//! functions here open the layer's file if it has one, else the plain game's.
//!
//! What the layer holds is listed once at the start, so a file it lacks costs no look at the
//! card (some 57 ms each on the Vita). Without a layer each function is `std::fs`'s own behind
//! one test, and paths outside the layer's folder (saves, settings) go through unchanged.
//!
//! `layer.txt` makes a folder a layer:
//! ```text
//! NVL1
//! base <hex id>              (the plain cook it was made over: its cook-id.txt)
//! gone <relative path>       (a loose file of the plain game that is not there with the mods)
//! name <text>, mod <text>    (what the player calls it, and each mod in it)
//! size <bytes>
//! ```
//! Files of a pack (`<stem>.idx` and `<stem>.000`...): the layer's index and parts have the
//! same names as the plain game's. A part asked for by its plain number is the plain game's;
//! the layer's own are numbered from [`LAYER_PARTS`] on, so that a part's number always says
//! whose it is.
//!
//! The single files of a cook lie in one pack (`crate::datapack`): once a folder's is mounted, its
//! files are found there, whichever of the two folders it is of, as if they lay in the folder.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use crate::datapack::{self, Entry, Found};
use crate::table::Sheet;

pub const LAYER_FILE: &str = "layer.txt";
/// One line in the plain game's cooked folder: which cook it is.
pub const COOK_ID_FILE: &str = "cook-id.txt";
/// The plugins of a cook in load order, one a line: known before the game's data is read.
pub const PLUGINS_FILE: &str = "plugins.txt";
/// The first number of a layer's own pack parts (the plain game has some 160 parts in all).
pub const LAYER_PARTS: u16 = 0x4000;

/// Why a layer cannot be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Made over another cook of the game than the one on the card.
    OtherBase,
    /// `layer.txt` or the folder does not read.
    Damaged,
}

impl Refused {
    /// For the player.
    pub fn text(self) -> &'static str {
        match self {
            Refused::OtherBase => "The game's data on this card is not the one these mods were cooked for. Cook the mods again on the PC.",
            Refused::Damaged => "The files of these mods are not whole. Copy them to the card again.",
        }
    }
}

/// What a layer says of itself, for the player.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub name: String,
    pub mods: Vec<String>,
    pub size: u64,
}

/// `layer.txt`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Text {
    base: String,
    gone: HashSet<String>,
    about: About,
}

impl Text {
    fn parse(text: &str) -> Option<Text> {
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        if lines.next()?.trim_end() != "NVL1" {
            return None;
        }
        let mut out = Text::default();
        for l in lines {
            match l.split_once(' ') {
                Some(("base", id)) => out.base = id.trim().to_ascii_lowercase(),
                Some(("gone", path)) => {
                    out.gone.insert(path.trim_end().replace('\\', "/").to_lowercase());
                }
                Some(("name", n)) => out.about.name = n.trim().to_string(),
                Some(("mod", n)) => out.about.mods.push(n.trim().to_string()),
                Some(("size", n)) => out.about.size = n.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        (!out.base.is_empty()).then_some(out)
    }
}

fn layer_text(top: &Path) -> io::Result<String> {
    std::fs::read_to_string(top.join(LAYER_FILE))
}

/// Reads and checks `top`'s `layer.txt` against the plain game's cook in `base`: its text and
/// what it says, or None when `top` is a whole cook of its own.
fn look(top: &Path, base: &Path) -> Result<Option<(String, Text)>, Refused> {
    let text = match layer_text(top) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Refused::Damaged),
    };
    let parsed = Text::parse(&text).ok_or(Refused::Damaged)?;
    if cook_id(base).is_none_or(|id| id != parsed.base) {
        return Err(Refused::OtherBase);
    }
    Ok(Some((text, parsed)))
}

/// The plain game's cook in `base`, as its layers name it.
pub fn cook_id(base: &Path) -> Option<String> {
    let id = std::fs::read_to_string(base.join(COOK_ID_FILE)).ok()?;
    Some(id.trim_start_matches('\u{feff}').trim().to_ascii_lowercase())
}

/// What the layer in `top` says of itself (None: its `layer.txt` is not there or does not read), and whether it was
/// made over the cook `id`. One look at the card.
pub fn about(top: &Path, id: Option<&str>) -> Option<(About, bool)> {
    let t = Text::parse(&layer_text(top).ok()?)?;
    let fits = id == Some(t.base.as_str());
    Some((t.about, fits))
}

/// Whether the cooked folder `top` is a layer that can be played over `base` (false: a whole
/// cook of its own), or why it cannot.
pub fn check(top: &Path, base: &Path) -> Result<bool, Refused> {
    look(top, base).map(|l| l.is_some())
}

/// A layer, and what it holds.
pub struct Layer {
    top: PathBuf,
    base: PathBuf,
    /// Paths in the cooked folder, lower case, `/` between folders.
    gone: HashSet<String>,
    files: HashSet<String>,
    dirs: HashSet<String>,
    stamp: u64,
    /// While mods are cooked: the layer is being made, so each file is looked for.
    making: bool,
}

impl Layer {
    /// The layer in `top` over the plain game's cook in `base`; None when `top` has no
    /// `layer.txt` (a whole cook).
    pub fn open(top: &Path, base: &Path) -> Result<Option<Layer>, Refused> {
        let Some((text, said)) = look(top, base)? else { return Ok(None) };
        let mut l = Layer { top: top.to_path_buf(), base: base.to_path_buf(), gone: said.gone, files: HashSet::new(), dirs: HashSet::new(), making: false, stamp: crate::voice_times::checksum(text.as_bytes()) };
        let names = std::fs::read_dir(top).map_err(|_| Refused::Damaged)?;
        l.walk(names, "").map_err(|_| Refused::Damaged)?;
        // What its pack holds, and the folders of that.
        if let Some((pack, _)) = datapack::within(&l.top) {
            for (name, _) in pack.files() {
                let name = name.to_lowercase();
                let mut dir = name.as_str();
                while let Some((d, _)) = dir.rsplit_once('/') {
                    if !l.dirs.insert(d.to_string()) {
                        break;
                    }
                    dir = d;
                }
                l.files.insert(name);
            }
        }
        Ok(Some(l))
    }

    /// Notes what is in a folder (`rel`: its path with a `/` after it). A cooked file has a dot
    /// in its name and a folder has none: asking the card which it is would take the Vita as
    /// long as opening it.
    fn walk(&mut self, names: std::fs::ReadDir, rel: &str) -> io::Result<()> {
        for e in names {
            let e = e?;
            let key = format!("{rel}{}", e.file_name().to_string_lossy().to_lowercase());
            if !key[rel.len()..].contains('.') {
                if let Ok(inside) = std::fs::read_dir(e.path()) {
                    self.walk(inside, &format!("{key}/"))?;
                    self.dirs.insert(key);
                    continue;
                }
            }
            self.files.insert(key);
        }
        Ok(())
    }

    /// The path in the cooked folder of `path`; None for one outside of it.
    fn rel(&self, path: &Path) -> Option<String> {
        datapack::rel(&self.top, path)
    }

    /// Where `path` (as in the layer's folder) lies: the layer's file, else the plain game's. A
    /// file that is gone keeps the layer's path, where there is none.
    pub fn at<'a>(&self, path: &'a Path) -> Cow<'a, Path> {
        let Some(rel) = self.rel(path).filter(|r| !r.is_empty()) else { return Cow::Borrowed(path) };
        if let Some((stem, part)) = part_of(&rel) {
            return Cow::Owned(match part.checked_sub(LAYER_PARTS) {
                Some(own) => self.top.join(format!("{stem}.{own:03}")),
                None => self.base.join(&rel),
            });
        }
        let key = rel.to_lowercase();
        if self.holds(&key) || self.gone.contains(&key) {
            Cow::Owned(self.top.join(rel))
        } else {
            Cow::Owned(self.base.join(rel))
        }
    }

    /// The plain game's file for `path`, whatever the layer has.
    pub fn below<'a>(&self, path: &'a Path) -> Cow<'a, Path> {
        self.rel(path).map_or(Cow::Borrowed(path), |rel| Cow::Owned(self.base.join(rel)))
    }

    /// Whether the layer itself has the file.
    pub fn has(&self, path: &Path) -> bool {
        self.rel(path).is_some_and(|r| self.holds(&r.to_lowercase()))
    }

    fn holds(&self, key: &str) -> bool {
        self.files.contains(key) || self.making && self.top.join(key).is_file()
    }

    fn has_dir(&self, path: &Path) -> bool {
        self.rel(path).is_some_and(|r| self.dirs.contains(&r.to_lowercase()) || self.making && self.top.join(r).is_dir())
    }

    /// What is in folder `dir`, the layer's and the plain game's together, as paths in `dir`.
    fn list(&self, dir: &Path, whole: bool) -> io::Result<Vec<PathBuf>> {
        let Some(rel) = self.rel(dir) else { return names(dir, whole).map(|n| n.into_iter().map(|n| dir.join(n)).collect()) };
        let of = |cook: &Path| if rel.is_empty() { cook.to_path_buf() } else { cook.join(&rel) };
        let inside = if rel.is_empty() { String::new() } else { format!("{}/", rel.to_lowercase()) };
        let mine = if rel.is_empty() || self.has_dir(dir) { Some(names(&of(&self.top), whole)?) } else { None };
        let mut had: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for n in mine.iter().flatten() {
            match part_of(n) {
                Some((stem, part)) => out.push(dir.join(format!("{stem}.{:03}", part.saturating_add(LAYER_PARTS)))),
                None => {
                    had.insert(n.to_lowercase());
                    out.push(dir.join(n));
                }
            }
        }
        let below = match names(&of(&self.base), whole) {
            Ok(b) => b,
            // A folder only the layer has.
            Err(e) if mine.is_some() && e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        for n in below {
            let key = n.to_lowercase();
            if !had.contains(&key) && !self.gone.contains(&format!("{inside}{key}")) {
                out.push(dir.join(n));
            }
        }
        Ok(out)
    }
}

/// A pack's part: its path without the number, and the number (`voice/voices.012`).
fn part_of(rel: &str) -> Option<(&str, u16)> {
    let (stem, n) = rel.rsplit_once('.')?;
    (n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.parse().ok()).flatten().map(|n| (stem, n))
}

/// The names in a folder, its pack's too; with `whole` an entry that does not read is an error,
/// else left out.
fn names(dir: &Path, whole: bool) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    let mut ask = true;
    if let Some((pack, rel)) = datapack::within(dir) {
        out = pack.list(&rel).into_iter().map(str::to_string).collect();
        ask = pack.beside(&rel);
    }
    if !ask && out.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    if ask {
        let had: HashSet<String> = out.iter().map(|n| n.to_lowercase()).collect();
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for e in entries {
                    match e {
                        Ok(e) => {
                            let name = e.file_name().to_string_lossy().into_owned();
                            if had.is_empty() || !had.contains(&name.to_lowercase()) {
                                out.push(name);
                            }
                        }
                        Err(e) if whole => return Err(e),
                        Err(_) => {}
                    }
                }
            }
            Err(e) if out.is_empty() => return Err(e),
            Err(_) => {}
        }
    }
    Ok(out)
}

static LAYER: OnceLock<Layer> = OnceLock::new();

/// Plays with `layer` from now on. Once a run, before anything cooked is read; false when one
/// is set already.
pub fn set(layer: Layer) -> bool {
    LAYER.set(layer).is_ok()
}

/// A tool of the cooker that cooks mods (`NVV_COOK_OUT` made over `NVV_COOK_BASE`): what is not made (yet) in the
/// one folder is read from the other, the plain game's cook.
pub fn make_over_base() {
    let dir = |name: &str| std::env::var_os(name).map(PathBuf::from);
    if let (Some(top), Some(base)) = (dir("NVV_COOK_OUT"), dir("NVV_COOK_BASE")) {
        datapack::mount(&base);
        set(Layer { top, base, gone: HashSet::new(), files: HashSet::new(), dirs: HashSet::new(), stamp: 0, making: true });
    }
}

/// Which layer is played, for what is kept from one start to the next; 0 without one.
pub fn stamp() -> u64 {
    LAYER.get().map_or(0, |l| l.stamp)
}

/// Where the cooked file `path` lies.
pub fn at(path: &Path) -> Cow<'_, Path> {
    match LAYER.get() {
        None => Cow::Borrowed(path),
        Some(l) => l.at(path),
    }
}

/// The plain game's file, whatever the layer has: for packs, whose two indexes are both read.
pub fn below(path: &Path) -> Cow<'_, Path> {
    match LAYER.get() {
        None => Cow::Borrowed(path),
        Some(l) => l.below(path),
    }
}

/// Whether a layer is played and has the file itself.
pub fn layer_has(path: &Path) -> bool {
    LAYER.get().is_some_and(|l| l.has(path))
}

/// What is known of a cooked file.
#[derive(Clone, Copy, Debug)]
pub struct Meta {
    len: u64,
    modified: Option<SystemTime>,
}

impl Meta {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// When it was put there (for a file of the pack: when the pack was).
    pub fn modified(&self) -> io::Result<SystemTime> {
        self.modified.ok_or_else(|| io::ErrorKind::Unsupported.into())
    }

    fn of(m: &std::fs::Metadata) -> Meta {
        Meta { len: m.len(), modified: m.modified().ok() }
    }
}

/// A cooked file, open: one of the card, or its place in the pack.
#[derive(Debug)]
pub struct Cooked(Is);

#[derive(Debug)]
enum Is {
    File(File),
    Part { file: Arc<File>, start: u64, len: u64, at: u64, modified: Option<SystemTime> },
    /// A list kept as a table, as its text; a packed file, unpacked.
    Text(io::Cursor<Vec<u8>>, Option<SystemTime>),
}

impl Cooked {
    pub fn metadata(&self) -> io::Result<Meta> {
        Ok(match &self.0 {
            Is::File(f) => Meta::of(&f.metadata()?),
            Is::Part { len, modified, .. } => Meta { len: *len, modified: *modified },
            Is::Text(t, modified) => Meta { len: t.get_ref().len() as u64, modified: *modified },
        })
    }
}

impl Read for Cooked {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            Is::File(f) => f.read(out),
            Is::Part { file, start, len, at, .. } => {
                let n = out.len().min(usize::try_from(len.saturating_sub(*at)).unwrap_or(usize::MAX));
                crate::texpak::read_at(file, &mut out[..n], *start + *at)?;
                *at += n as u64;
                Ok(n)
            }
            Is::Text(t, _) => t.read(out),
        }
    }
}

impl Seek for Cooked {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match &mut self.0 {
            Is::File(f) => f.seek(to),
            Is::Part { len, at, .. } => {
                let to = match to {
                    SeekFrom::Start(n) => Some(n),
                    SeekFrom::End(n) => len.checked_add_signed(n),
                    SeekFrom::Current(n) => at.checked_add_signed(n),
                };
                *at = to.ok_or(io::ErrorKind::InvalidInput)?;
                Ok(*at)
            }
            Is::Text(t, _) => t.seek(to),
        }
    }
}

/// `path` in the pack of its folder (None: to be asked of the card), or that it is not there.
fn packed(path: &Path) -> io::Result<Option<(Arc<datapack::DataPack>, Entry)>> {
    match datapack::find(path) {
        Found::In(pack, e) => Ok(Some((pack, e))),
        Found::Nowhere => Err(io::ErrorKind::NotFound.into()),
        Found::Card => Ok(None),
    }
}

pub fn open(path: impl AsRef<Path>) -> io::Result<Cooked> {
    let path = at(path.as_ref());
    Ok(Cooked(match packed(&path)? {
        None => Is::File(File::open(&path)?),
        Some((pack, e)) if e.table || e.packed => Is::Text(io::Cursor::new(pack.read(e)?), pack.modified),
        Some((pack, e)) => Is::Part { file: pack.part(e.part)?, start: u64::from(e.offset), len: u64::from(e.len), at: 0, modified: pack.modified },
    }))
}

/// A file that never lies in the pack of single files: a part of another pack.
pub fn open_beside(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(at(path.as_ref()))
}

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = at(path.as_ref());
    match packed(&path)? {
        None => std::fs::read(&path),
        Some((pack, e)) => pack.read(e),
    }
}

pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let path = at(path.as_ref());
    match packed(&path)? {
        None => std::fs::read_to_string(&path),
        Some((pack, e)) => text_of(pack.read(e)?),
    }
}

fn text_of(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
}

/// A list, for reading line by line: its table where the pack has one ([`crate::table::LISTS`]).
pub fn lines(path: impl AsRef<Path>) -> io::Result<Sheet> {
    let path = at(path.as_ref());
    match packed(&path)? {
        None => std::fs::read_to_string(&path).map(Sheet::Text),
        Some((pack, e)) if e.table => pack.table(e).map(Sheet::Table),
        Some((pack, e)) => text_of(pack.read(e)?).map(Sheet::Text),
    }
}

pub fn metadata(path: impl AsRef<Path>) -> io::Result<Meta> {
    let path = at(path.as_ref());
    match packed(&path)? {
        None => std::fs::metadata(&path).map(|m| Meta::of(&m)),
        Some((pack, e)) => Ok(Meta { len: u64::from(e.whole), modified: pack.modified }),
    }
}

/// Whether the file is there.
pub fn exists(path: impl AsRef<Path>) -> bool {
    let path = at(path.as_ref());
    match datapack::find(&path) {
        Found::In(..) => true,
        Found::Nowhere => false,
        Found::Card => path.exists(),
    }
}

/// Whether the folder is there.
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    match LAYER.get() {
        None => there(path),
        Some(l) => l.has_dir(path) || there(&l.below(path)),
    }
}

fn there(dir: &Path) -> bool {
    match datapack::within(dir) {
        Some((pack, rel)) if !pack.list(&rel).is_empty() => true,
        Some((pack, rel)) if !pack.beside(&rel) => false,
        _ => dir.is_dir(),
    }
}

/// What is in a folder, as paths to give to the functions here (entries that do not read are
/// left out).
pub fn list(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    entries(dir.as_ref(), false)
}

/// As [`list`], an error when not every entry reads.
pub fn list_whole(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    entries(dir.as_ref(), true)
}

fn entries(dir: &Path, whole: bool) -> io::Result<Vec<PathBuf>> {
    match LAYER.get() {
        None => names(dir, whole).map(|n| n.into_iter().map(|n| dir.join(n)).collect()),
        Some(l) => l.list(dir, whole),
    }
}

/// A file's name, for the paths [`list`] gives.
pub fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texpak::{self, Entry};

    fn put(dir: &Path, rel: &str, b: impl AsRef<[u8]>) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }

    fn fresh(what: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv_files_{what}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A pack's index and one part, by hand: a size of 0 is an entry without bytes.
    fn pack(dir: &Path, stem: &str, files: &[(u64, &str)]) {
        let mut files = files.to_vec();
        files.sort_by_key(|f| f.0);
        let mut idx = texpak::MAGIC.to_vec();
        idx.extend(texpak::VERSION.to_le_bytes());
        idx.extend((files.len() as u32).to_le_bytes());
        let mut part = Vec::new();
        for (key, b) in files {
            idx.extend(key.to_le_bytes());
            idx.extend([0u8; 4]);
            idx.extend((part.len() as u32).to_le_bytes());
            idx.extend((b.len() as u32).to_le_bytes());
            part.extend_from_slice(b.as_bytes());
        }
        put(dir, &format!("{stem}.idx"), idx);
        put(dir, &format!("{stem}.000"), part);
    }

    /// A voice pack's index, its rows `(key, offset, length)` in part 0.
    fn voices(rows: &[(u64, u32, u32)]) -> Vec<u8> {
        let mut rows = rows.to_vec();
        rows.sort_by_key(|r| (r.0 & 0xFF, r.0));
        let mut out = b"NVVP\x02\0\0\0".to_vec();
        out.extend((rows.len() as u32).to_le_bytes());
        for b in 0..=256u64 {
            out.extend((rows.iter().filter(|r| (r.0 & 0xFF) < b).count() as u32).to_le_bytes());
        }
        for (key, off, len) in rows {
            out.extend(key.to_le_bytes());
            out.extend([0u8; 4]);
            out.extend(off.to_le_bytes());
            out.extend(len.to_le_bytes());
        }
        out
    }

    #[test]
    fn layer_text_reads_paths_with_spaces_and_refuses_other_files() {
        let t = Text::parse("NVL1\r\nbase 00Ab\r\ngone sound/A File.wav\r\ngone weapon\\1.txt\r\nlater words\r\n").unwrap();
        assert_eq!(t.base, "00ab");
        assert!(t.gone.contains("sound/a file.wav") && t.gone.contains("weapon/1.txt") && t.gone.len() == 2);
        assert!(Text::parse("NVL2\nbase 1\n").is_none() && Text::parse("NVL1\ngone a\n").is_none() && Text::parse("").is_none());
    }

    #[test]
    fn only_a_layer_of_the_cook_on_the_card_plays() {
        let d = fresh("ids");
        let (top, base) = (d.join("mods/cooked"), d.join("cooked"));
        put(&base, "game.snap", "game");
        put(&top, "game.snap", "game with mods");
        // No layer.txt: a whole cook of its own, whatever the plain game is.
        assert_eq!(check(&top, &base), Ok(false));
        assert!(Layer::open(&top, &base).unwrap().is_none());
        // The plain game says no id, then another, then the one.
        put(&top, "layer.txt", "NVL1\nbase 12ab\n");
        assert_eq!(check(&top, &base), Err(Refused::OtherBase));
        put(&base, "cook-id.txt", "12ac\n");
        assert_eq!(check(&top, &base), Err(Refused::OtherBase));
        assert_eq!(Layer::open(&top, &base).err(), Some(Refused::OtherBase));
        put(&base, "cook-id.txt", "12AB\r\n");
        assert_eq!(check(&top, &base), Ok(true));
        assert!(Layer::open(&top, &base).unwrap().is_some());
        put(&top, "layer.txt", "half a fi");
        assert_eq!(check(&top, &base), Err(Refused::Damaged));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The one test that sets the process's layer: everything that reads cooked files, through it.
    #[test]
    fn every_reader_takes_the_layers_file_else_the_plain_games() {
        let d = fresh("read");
        let (top, base) = (d.join("mods/cooked"), d.join("cooked"));
        put(&base, "cook-id.txt", "77\n");
        put(&base, "places.txt", "plain");
        put(&base, "actors/gore.txt", "plain gore");
        put(&base, "actors/loot.txt", "plain loot");
        put(&base, "weapon/0001.txt", "gun one");
        put(&base, "weapon/0002.txt", "gun two");
        put(&base, "weapon/0003.txt", "gun three");
        put(&base, "plugins.txt", "FalloutNV.esm\n");
        put(&top, "layer.txt", "NVL1\nbase 77\ngone weapon/0003.txt\ngone textures/cc/00000000000000cc.dds\n");
        put(&top, "actors/Loot.txt", "mods' loot");
        put(&top, "weapon/0002.txt", "gun two, better");
        put(&top, "weapon/01000004.txt", "a mod's gun");
        put(&top, "newdir/a.txt", "only the mods'");
        // Packs: key 1 only the plain game's, 2 in both, 3 gone, 4 only the mods'.
        pack(&base, "textures/textures", &[(1, "one"), (2, "two"), (3, "three")]);
        pack(&top, "textures/textures", &[(2, "TWO!"), (3, ""), (4, "four")]);
        // Key 3 also lies loose in the plain game's folder: gone all the same.
        put(&base, "textures/00/0000000000000003.dds", b"three");
        pack(&base, "packs/models", &[(1, "m1"), (2, "m2")]);
        pack(&top, "packs/models", &[(1, "")]);
        // A pack the layer does not touch.
        pack(&base, "packs/anims", &[(9, "walk")]);
        let world = |x: i32| crate::cell_path(&top, crate::EXTERIOR_DIR, 0x3C, (x, 0));
        let key = |x: i32| crate::worldpak::key(&world(x).strip_prefix(&top).unwrap().to_string_lossy());
        pack(&base, "world/world", &[(key(0), "cell 0"), (key(1), "cell 1"), (key(2), "cell 2")]);
        pack(&top, "world/world", &[(key(1), "cell 1 with mods"), (key(2), "")]);
        // Voices and lips: their own kind of index.
        put(&base, "voice/voices.idx", voices(&[(1, 0, 5), (2, 5, 5)]));
        put(&base, "voice/voices.000", "aaaaabbbbb");
        put(&top, "voice/voices.idx", voices(&[(2, 0, 3), (0x101, 0, 0)]));
        put(&top, "voice/voices.000", "BBB");
        let lip = |frames: usize| crate::lips::LipAnim::encode(0, &vec![[0.5; crate::lips::CHANNELS]; frames]);
        crate::lips::write_pack(&base, vec![(1, lip(1)), (2, lip(2)), (3, lip(3))]).unwrap();
        crate::lips::write_pack(&top, vec![(2, lip(20)), (3, Vec::new()), (4, lip(4))]).unwrap();

        // Before a layer is set, a folder is only itself.
        assert_eq!(at(&top.join("places.txt")), top.join("places.txt"));
        assert_eq!((stamp(), layer_has(&top.join("layer.txt"))), (0, false));
        assert!(!exists(top.join("places.txt")) && exists(base.join("places.txt")));

        let l = Layer::open(&top, &base).unwrap().unwrap();
        assert!(set(l) && stamp() != 0);

        // Loose files, by any case, with `..` in the path, and outside the folder.
        let text = |p: &str| read_to_string(top.join(p)).ok();
        assert_eq!(text("places.txt").as_deref(), Some("plain"));
        assert_eq!(text("actors/loot.txt").as_deref(), Some("mods' loot"));
        assert_eq!(text("weapon/../actors/gore.txt").as_deref(), Some("plain gore"));
        assert_eq!(text("weapon/0003.txt"), None);
        assert_eq!(text("nowhere.txt"), None);
        assert!(!exists(top.join("weapon/0003.txt")) && exists(top.join("weapon/0001.txt")));
        assert_eq!(metadata(top.join("weapon/0002.txt")).unwrap().len(), 15);
        let save = d.join("mods/saves/save.txt");
        assert_eq!(at(&save), save);
        assert_eq!(read_to_string(base.join("actors/loot.txt")).unwrap(), "plain loot");

        // Folders.
        let mut l: Vec<String> = list(top.join("weapon")).unwrap().iter().map(|p| name(p)).collect();
        l.sort();
        assert_eq!(l, ["0001.txt", "0002.txt", "01000004.txt"]);
        assert_eq!(list(top.join("newdir")).unwrap(), [top.join("newdir").join("a.txt")]);
        assert!(list(top.join("nodir")).is_err());
        assert!(is_dir(top.join("actors")) && is_dir(top.join("newdir")) && is_dir(top.join("packs")) && !is_dir(top.join("nodir")));
        let mut v: Vec<String> = list(top.join("voice")).unwrap().iter().map(|p| name(p)).collect();
        v.sort();
        assert_eq!(v, ["voices.000", "voices.16384", "voices.idx"], "both parts 0, each with its number");
        assert_eq!(read(top.join("voice/voices.000")).unwrap(), b"aaaaabbbbb");
        assert_eq!(read(top.join("voice/voices.16384")).unwrap(), b"BBB");

        // The kept small files are the two folders' together.
        let at_pack = d.join("mods/small.pack");
        assert_eq!(crate::small::keep(&top, &at_pack, "s").0, 4, "three guns and the plugins");
        assert_eq!(crate::small::text(&top, "weapon", "0002.txt").as_deref(), Some("gun two, better"));
        assert_eq!(crate::small::text(&top, "weapon", "0001.txt").as_deref(), Some("gun one"));
        assert!(crate::small::text(&top, "weapon", "0003.txt").is_none());
        assert_eq!(crate::small::text(&top, "", PLUGINS_FILE).as_deref(), Some("FalloutNV.esm\n"));

        // Packs: the layer's entry first, one of size 0 is not there, parts of the two folders
        // with the same number are different files.
        let p = texpak::pack(&top).unwrap();
        assert_eq!((p.len(), p.parts()), (3, 2));
        let tex = |k: u64| p.read(&format!("{k:016x}.dds"));
        assert_eq!((tex(1).as_deref(), tex(2).as_deref()), (Some(&b"one"[..]), Some(&b"TWO!"[..])));
        assert_eq!((tex(3), tex(4).as_deref()), (None, Some(&b"four"[..])));
        assert!(p.is_gone("0000000000000003.dds") && !p.is_gone("0000000000000001.dds") && !p.is_gone("0000000000000008.dds"));
        assert_eq!(crate::read_texture(&top, "0000000000000003.dds"), None, "gone, though the plain game has it loose too");
        // Read together, those of one part lie apart from the other's.
        let mut all: Vec<Entry> = p.in_order();
        all.sort_by_key(|e| (e.part, e.offset));
        assert_eq!(texpak::runs(&all).len(), 2);
        let model = |n: &str| texpak::read_actor_file(&top, "models", n);
        assert_eq!((model("0000000000000001.nvm"), model("0000000000000002.nvm").as_deref()), (None, Some(&b"m2"[..])));
        assert_eq!(texpak::read_actor_file(&top, "anims", "0000000000000009.nvk").as_deref(), Some(&b"walk"[..]));
        let cell = |x: i32| crate::worldpak::read(&top, &world(x));
        assert_eq!((cell(0).as_deref(), cell(1).as_deref(), cell(2)), (Some(&b"cell 0"[..]), Some(&b"cell 1 with mods"[..]), None));
        assert!(crate::worldpak::lacks(&top, &world(2)) && !crate::worldpak::lacks(&top, &world(0)));

        let own = crate::voice_times::Prepared::open_layer(&top.join("voice")).unwrap();
        assert_eq!(own.find(2), Some((LAYER_PARTS, 0, 3, None)));
        assert_eq!(own.find(0x101), Some((LAYER_PARTS, 0, 0, None)), "gone, for the caller to see");
        assert_eq!(own.find(1), None);

        let lips = crate::lips::LipPack::open(&top).unwrap();
        let frames = |k: u64| lips.read(k).map(|a| a.frames);
        assert_eq!((frames(1), frames(2), frames(3), frames(4), frames(5)), (Some(1), Some(20), None, Some(4), None));

        // The plain folder is read as ever beside it.
        assert_eq!(texpak::pack(&base).unwrap().len(), 3);
        drop(lips);
        let _ = std::fs::remove_dir_all(d);
    }
}
