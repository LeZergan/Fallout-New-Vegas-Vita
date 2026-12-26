//! Saved games in slots, as the original keeps them: an autosave (doors, travel, now and
//! then), a quicksave, and numbered saves the player makes ("Save 12"), each a folder under
//! `ux0:data/newvitas/saves/` holding New Vitas's own save (`save.txt`, [`crate::save`]),
//! NVForever's game (`nvf.json`) and what the load list shows (`info.txt`: who, which level,
//! where, the game's hour, the time played, when it was written).
//!
//! A slot is written whole into `<slot>.tmp/` and only then put in place of the old one, so
//! a save cut short (the battery, a crash) leaves the last good one; a `.tmp` left complete
//! (its `info.txt` is written last) between the two steps is taken up by [`list`].

use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum encoded game snapshot on the handheld, shared by writer and reader.
pub const MAX_GAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_WORLD_BYTES: usize = 16 * 1024 * 1024;

/// A single pending event, like vita/nvv-game/src/save.rs AutoSaves and
/// fallout/misc/saveload/bgssaveloadmanager.cpp QueueAutosave @fnv 0x00851d30,
/// ProcessQueuedSaveLoad @fnv 0x00851d90. Keep the port's one-second delay
/// after a transition. The optional minute countdown is independent of events.
#[derive(Default)]
pub struct AutoSaves {
    event: Option<f32>,
    elapsed: f32,
}

impl AutoSaves {
    pub fn queue(&mut self) {
        self.event.get_or_insert(1.0);
    }

    /// The place arrived at is whole: a save waiting for that is due now. False with none.
    pub fn arrived(&mut self) -> bool {
        self.event = self.event.map(|_| 0.0);
        self.event.is_some()
    }

    pub fn tick(&mut self, dt: f32, periodic: bool, allowed: bool) -> bool {
        if let Some(left) = &mut self.event {
            *left = (*left - dt).max(0.0);
        }
        self.elapsed = if periodic { (self.elapsed + dt).min(60.0) } else { 0.0 };
        if !allowed || (self.event != Some(0.0) && self.elapsed < 60.0) {
            return false;
        }
        *self = Self::default();
        true
    }
}

/// Which save a slot is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Auto,
    Quick,
    /// The story's own save (`SystemSave`, before Hoover Dam): one slot, only scripts write it.
    System,
    Manual(u32),
}

impl Kind {
    /// The slot's folder name.
    pub fn dir_name(self) -> String {
        match self {
            Kind::Auto => "auto".into(),
            Kind::Quick => "quick".into(),
            Kind::System => "system".into(),
            Kind::Manual(n) => format!("save{n:04}"),
        }
    }

    /// [`Kind::label`] with the interface's words in braces (`Ui::phrase`).
    pub fn phrase(self) -> String {
        match self {
            Kind::Auto => "{Autosave}".into(),
            Kind::Quick => "{Quicksave}".into(),
            Kind::System => "{System Save}".into(),
            Kind::Manual(n) => format!("{{Save}} {n}"),
        }
    }

    /// As the load list names it [as the original's: "Autosave", "Quicksave", "Save 12"].
    pub fn label(self) -> String {
        match self {
            Kind::Auto => "Autosave".into(),
            Kind::Quick => "Quicksave".into(),
            Kind::System => "System Save".into(),
            Kind::Manual(n) => format!("Save {n}"),
        }
    }

    fn text(self) -> String {
        match self {
            Kind::Auto => "auto".into(),
            Kind::Quick => "quick".into(),
            Kind::System => "system".into(),
            Kind::Manual(n) => format!("manual {n}"),
        }
    }

    fn parse(s: &str) -> Option<Kind> {
        let mut f = s.split_whitespace();
        match f.next()? {
            "auto" => Some(Kind::Auto),
            "quick" => Some(Kind::Quick),
            "system" => Some(Kind::System),
            "manual" => Some(Kind::Manual(f.next()?.parse().ok()?)),
            _ => None,
        }
    }
}

/// What the load list shows of a save.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub kind: Kind,
    pub name: String,
    pub level: u32,
    pub place: String,
    /// The game's hour (0-24).
    pub hour: f32,
    /// Seconds played.
    pub played: f32,
    /// When it was written (seconds since 1970).
    pub written: u64,
    /// The plugins it was made with, in load order (empty in a save from before they were kept).
    pub plugins: Vec<String>,
}

impl Meta {
    pub fn to_text(&self) -> String {
        // Before `written`, which ends a whole file. 255 plugins of long names would pass what
        // [`inspect`] reads, and the save with it: then without the list.
        let plugins: String = self.plugins.iter().map(|p| format!("plugin {}\n", p.replace('\n', " "))).collect();
        let plugins = if plugins.len() > 12 << 10 { "" } else { plugins.as_str() };
        format!(
            "kind {}\nname {}\nlevel {}\nplace {}\nhour {:.3}\nplayed {:.1}\n{plugins}written {}\n",
            self.kind.text(),
            self.name.replace('\n', " "),
            self.level,
            self.place.replace('\n', " "),
            self.hour,
            self.played,
            self.written
        )
    }

    pub fn parse(text: &str) -> Option<Meta> {
        let mut m = Meta { kind: Kind::Auto, name: String::new(), level: 1, place: String::new(), hour: 0.0, played: 0.0, written: 0, plugins: Vec::new() };
        let mut kind = None;
        for l in text.lines() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            match k {
                "kind" => kind = Kind::parse(v),
                "name" => m.name = v.to_string(),
                "level" => m.level = v.parse().unwrap_or(1),
                "place" => m.place = v.to_string(),
                "hour" => m.hour = v.parse().unwrap_or(0.0),
                "played" => m.played = v.parse().unwrap_or(0.0),
                "plugin" if !v.is_empty() => m.plugins.push(v.to_string()),
                "written" => m.written = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        m.kind = kind?;
        Some(m)
    }

    /// The time played as the list shows it (`12:05` hours and minutes).
    pub fn played_text(&self) -> String {
        let m = (self.played / 60.0) as u64;
        format!("{}:{:02}", m / 60, m % 60)
    }

    /// The game's hour as a clock (`10:15`).
    pub fn hour_text(&self) -> String {
        let h = self.hour.rem_euclid(24.0);
        format!("{:02}:{:02}", h as u32, ((h.fract()) * 60.0) as u32)
    }
}

/// Register completion before dispatch. A worker-side lock cannot account
/// for work still waiting in the pool when the player exits or reloads.
#[derive(Default)]
pub struct PendingWrite {
    pending: Option<(Kind, std::sync::mpsc::Receiver<bool>)>,
}

impl PendingWrite {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn start(&mut self, kind: Kind, job: impl FnOnce() -> bool + Send + 'static,
                 spawn: impl FnOnce(Box<dyn FnOnce() + Send>)) -> bool {
        if self.busy() { return false; }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.pending = Some((kind, rx));
        spawn(Box::new(move || { let _ = tx.send(job()); }));
        true
    }

    pub fn poll(&mut self) -> Option<(Kind, bool)> {
        use std::sync::mpsc::TryRecvError;
        let (kind, rx) = self.pending.as_ref()?;
        let result = match rx.try_recv() {
            Ok(ok) => (*kind, ok),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => (*kind, false),
        };
        self.pending = None;
        Some(result)
    }

    pub fn wait(&mut self) -> Option<(Kind, bool)> {
        self.pending.take().map(|(kind, rx)| (kind, rx.recv().unwrap_or(false)))
    }
}

/// A save on the card.
#[derive(Clone, Debug)]
pub struct Slot {
    pub dir: PathBuf,
    pub meta: Meta,
    // Captured at listing so a same-second replacement cannot inherit
    // the old selection. Legacy slots have lengths only or no header.
    checksums: Option<[u32; 2]>,
}

impl Slot {
    /// New Vitas's save in it.
    pub fn save_file(&self) -> PathBuf {
        self.dir.join("save.txt")
    }

    /// Validate the bytes actually parsed, without reading either file
    /// twice or scanning every slot's payload when the menu opens.
    pub fn read_world(&self) -> Option<crate::save::SaveGame> {
        let mut text = String::new();
        std::fs::File::open(self.save_file()).ok()?.take(MAX_WORLD_BYTES as u64 + 1)
            .read_to_string(&mut text).ok()?;
        if text.len() > MAX_WORLD_BYTES
            || self.checksums.is_some_and(|c| crc32fast::hash(text.as_bytes()) != c[0]) {
            return None;
        }
        crate::save::SaveGame::parse(&text)
    }

    pub fn game_checksum(&self) -> Option<u32> {
        self.checksums.map(|c| c[1])
    }

    fn current(&self) -> Option<bool> {
        let (m, paired, checksums) = inspect(&self.dir)?;
        (m.kind == self.meta.kind && m.written == self.meta.written && checksums == self.checksums)
            .then_some(paired)
    }

    /// Recheck both payloads at selection. Only an intact world-only slot
    /// may start without a game snapshot.
    pub fn checked_game_file(&self) -> std::io::Result<Option<PathBuf>> {
        let _guard = SLOT_IO.lock().unwrap_or_else(|e| e.into_inner());
        self.current().map(|paired| paired.then(|| self.game_file()))
            .ok_or_else(|| std::io::Error::other("save changed or incomplete"))
    }

    /// NVForever's game in it.
    pub fn game_file(&self) -> PathBuf {
        self.dir.join("nvf.json")
    }
}

/// Check the exact buffer passed to the game decoder. Do not reread it
/// between verification and decoding.
pub fn read_game_bytes(path: &Path, checksum: Option<u32>) -> Result<Vec<u8>, String> {
    // Bound the encoded buffer before decoding on the handheld.
    const MAX_JSON: u64 = MAX_GAME_BYTES as u64;
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_JSON + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("cannot read {} ({e})", path.display()))?;
    if bytes.len() as u64 > MAX_JSON { return Err("game snapshot exceeds 16 MiB".into()); }
    if checksum.is_some_and(|expected| crc32fast::hash(&bytes) != expected) {
        return Err(format!("game checksum mismatch in {}", path.display()));
    }
    Ok(bytes)
}

/// Seconds since 1970 now (0 when the clock cannot be read).
pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// Menu reads must never recover a temporary directory while a worker is
// still writing it. This lock also covers imports and slot deletion.
static SLOT_IO: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn canonical(name: &str) -> bool {
    matches!(name, "auto" | "quick" | "system") || name.strip_prefix("save")
        .and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| Kind::Manual(n).dir_name() == name)
}

// New metadata starts with both lengths, so a torn file cannot look like
// legacy metadata. Older slots can be world-only (including migrations).
fn complete(dir: &Path) -> Option<Meta> {
    inspect(dir).map(|(meta, _, _)| meta)
}

fn inspect(dir: &Path) -> Option<(Meta, bool, Option<[u32; 2]>)> {
    if !std::fs::symlink_metadata(dir).ok()?.is_dir() { return None; }
    let mut text = String::new();
    std::fs::File::open(dir.join("info.txt")).ok()?.take(16385).read_to_string(&mut text).ok()?;
    if text.len() > 16384 || !text.ends_with('\n') { return None; }
    let meta = Meta::parse(&text)?;
    text.lines().last()?.strip_prefix("written ")?.parse::<u64>().ok()?;
    let size = |name: &str| std::fs::symlink_metadata(dir.join(name)).ok().filter(|m| m.is_file()).map(|m| m.len());
    let game_size = match std::fs::symlink_metadata(dir.join("nvf.json")) {
        Ok(m) if m.is_file() && m.len() > 0 => Some(m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => return None,
    };
    let world = size("save.txt")?;
    if world == 0 || world > MAX_WORLD_BYTES as u64 || game_size.unwrap_or(0) > MAX_GAME_BYTES as u64 {
        return None;
    }
    let mut checksums = None;
    if let Some(first) = text.lines().next()?.strip_prefix("sizes ") {
        let (w, g) = first.split_once(' ')?;
        if w.parse::<u64>().ok()? != world { return None; }
        let game = g.parse::<u64>().ok()?;
        if game_size != (game > 0).then_some(game) { return None; }
        let second = text.lines().nth(1)?;
        if let Some(pair) = second.strip_prefix("crc32 ") {
            let (w, rest) = pair.split_once(' ')?;
            let (g, m) = rest.split_once(' ')?;
            let fields = text.splitn(3, '\n').nth(2)?;
            if w.len() != 8 || g.len() != 8 || m.len() != 8 || !fields.starts_with("kind ")
                || crc32fast::hash(fields.as_bytes()) != u32::from_str_radix(m, 16).ok()? {
                return None;
            }
            checksums = Some([u32::from_str_radix(w, 16).ok()?, u32::from_str_radix(g, 16).ok()?]);
        } else if !second.starts_with("kind ") {
            return None;
        }
    } else if !text.starts_with("kind ") {
        return None;
    }
    Some((meta, game_size.is_some(), checksums))
}

// Only recovery must stream both files before choosing which copy to
// retire. In particular a torn payload can have the correct final length.
fn recoverable(dir: &Path, name: &str) -> bool {
    let Some((meta, paired, checksums)) = inspect(dir) else { return false };
    if meta.kind.dir_name() != name { return false; }
    let Some([world, game]) = checksums else { return true };
    let checksum = |file: &str, limit: usize| -> std::io::Result<u32> {
        let mut input = std::fs::File::open(dir.join(file))?.take(limit as u64 + 1);
        let mut hash = crc32fast::Hasher::new();
        let mut buf = [0; 8192];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 { return Ok(hash.finalize()); }
            hash.update(&buf[..n]);
        }
    };
    checksum("save.txt", MAX_WORLD_BYTES).ok() == Some(world)
        && (!paired || checksum("nvf.json", MAX_GAME_BYTES).ok() == Some(game))
}

fn recognized(slot: &Path) -> bool {
    complete(slot).is_some_and(|m| slot.ends_with(m.kind.dir_name()))
}

// Interrupted writes contain only these files. Never recursively clear
// an unrelated directory because its name happens to end in .tmp.
fn partial_write(tmp: &Path) -> std::io::Result<bool> {
    if !std::fs::symlink_metadata(tmp)?.is_dir() { return Ok(false); }
    for entry in std::fs::read_dir(tmp)? {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || !matches!(entry.file_name().to_str(), Some("save.txt" | "nvf.json" | "info.part")) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn promote(slot: &Path, tmp: &Path, previous: &Path) -> std::io::Result<()> {
    let had_slot = slot.try_exists()?;
    if had_slot {
        if !recognized(slot) || previous.try_exists()? {
            return Err(std::io::Error::other("cannot rotate save directories"));
        }
        if slot.join("nvf.json").try_exists()? && !tmp.join("nvf.json").try_exists()? {
            return Err(std::io::Error::other("missing game snapshot"));
        }
        std::fs::rename(slot, previous)?;
    }
    if let Err(e) = std::fs::rename(tmp, slot) {
        if had_slot {
            let _ = std::fs::rename(previous, slot);
        }
        return Err(e);
    }
    if had_slot {
        let _ = std::fs::remove_dir_all(previous);
    }
    Ok(())
}

fn recover(root: &Path, name: &str) -> std::io::Result<()> {
    let slot = root.join(name);
    let tmp = root.join(format!("{name}.tmp"));
    let previous = root.join(format!("{name}.prev"));
    let valid = |dir: &Path| recoverable(dir, name);
    if previous.try_exists()? {
        if !valid(&previous) {
            return Err(std::io::Error::other("unrecognized previous save"));
        }
        if !slot.try_exists()? {
            std::fs::rename(&previous, &slot)?;
        } else if valid(&slot) {
            std::fs::remove_dir_all(&previous)?;
        } else {
            // A crash after promotion can leave a truncated final payload.
            // Keep it for inspection and restore the intact previous save.
            let incomplete = root.join(format!("{name}.incomplete"));
            if incomplete.try_exists()? {
                return Err(std::io::Error::other("incomplete save with previous copy"));
            }
            std::fs::rename(&slot, &incomplete)?;
            std::fs::rename(&previous, &slot)?;
        }
    }
    if tmp.try_exists()? {
        if valid(&tmp) {
            promote(&slot, &tmp, &previous)?;
        } else if !tmp.join("info.txt").try_exists()? {
            if !partial_write(&tmp)? {
                return Err(std::io::Error::other("unrecognized temporary directory"));
            }
            std::fs::remove_dir_all(&tmp)?;
        } else {
            // Preserve a questionable copy for inspection without wedging
            // every later autosave. Do not overwrite an earlier quarantine.
            let incomplete = root.join(format!("{name}.incomplete"));
            if incomplete.try_exists()? {
                return Err(std::io::Error::other("incomplete save metadata or payload"));
            }
            std::fs::rename(&tmp, incomplete)?;
        }
    }
    Ok(())
}

/// Only recover canonical slot names. Never interpret another directory
/// with a .tmp suffix as an instruction to replace its neighbour.
pub fn list(root: &Path) -> Vec<Slot> {
    let _guard = SLOT_IO.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    for e in rd.flatten() {
        let file = e.file_name();
        let Some(n) = file.to_str() else { continue };
        let Some(name) = n.strip_suffix(".tmp").or_else(|| n.strip_suffix(".prev")) else { continue };
        if canonical(name) && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = recover(root, name);
        }
    }
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<Slot> = rd.flatten().filter_map(|e| {
        let dir = e.path();
        let n = dir.file_name()?.to_str()?;
        if !canonical(n) || !e.file_type().ok()?.is_dir() { return None; }
        let (meta, _, checksums) = inspect(&dir)?;
        if meta.kind.dir_name() != n { return None; }
        Some(Slot { dir, meta, checksums })
    }).collect();
    out.sort_by(|a, b| b.meta.written.cmp(&a.meta.written).then_with(|| b.dir.cmp(&a.dir)));
    out
}

/// The saves the player made (numbered), the newest first: the save page's list under
/// its New Save [NVForever save-load.md: "New Save followed by existing manual saves newest
/// first"].
pub fn manual(root: &Path) -> Vec<Slot> {
    list(root).into_iter().filter(|s| matches!(s.meta.kind, Kind::Manual(_))).collect()
}

/// Deletes a save: its folder, only when it is one of `root`'s slots.
pub fn delete(root: &Path, slot: &Slot) -> std::io::Result<()> {
    let _guard = SLOT_IO.lock().unwrap_or_else(|e| e.into_inner());
    if slot.dir != root.join(slot.meta.kind.dir_name())
        || slot.current().is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a save slot"));
    }
    std::fs::remove_dir_all(&slot.dir)
}

/// The number the next numbered save takes.
pub fn next_number(root: &Path) -> u32 {
    next_manual(root, &list(root))
}

/// Compute once when the Save page opens. Skip damaged or foreign entries
/// that are deliberately absent from the menu.
pub fn next_manual(root: &Path, slots: &[Slot]) -> u32 {
    let last = slots.iter().filter_map(|s| match s.meta.kind {
        Kind::Manual(n) => Some(n),
        _ => None,
    }).max().unwrap_or(0);
    let mut n = last.checked_add(1).unwrap_or(1);
    while root.join(Kind::Manual(n).dir_name()).try_exists().unwrap_or(false) {
        n = n.checked_add(1).unwrap_or(1);
    }
    n
}

/// Writes a slot: `files` (name, bytes) and then its `info.txt`, into `<slot>.tmp`, put in
/// place of the slot after. Returns the slot's folder.
pub fn write(root: &Path, meta: &Meta, files: &[(&str, &[u8])]) -> std::io::Result<PathBuf> {
    store(root, meta, files, Destination::Any)
}

/// New Save must not replace a slot created or recovered since the menu opened.
pub fn create(root: &Path, meta: &Meta, files: &[(&str, &[u8])]) -> std::io::Result<PathBuf> {
    store(root, meta, files, Destination::New)
}

/// The confirmed slot may have changed while waiting for the worker.
pub fn replace(root: &Path, meta: &Meta, files: &[(&str, &[u8])], expected: &Slot) -> std::io::Result<PathBuf> {
    store(root, meta, files, Destination::Selected(expected))
}

enum Destination<'a> {
    Any,
    New,
    Selected(&'a Slot),
}

fn store(root: &Path, meta: &Meta, files: &[(&str, &[u8])], destination: Destination<'_>) -> std::io::Result<PathBuf> {
    let _guard = SLOT_IO.lock().unwrap_or_else(|e| e.into_inner());
    let name = meta.kind.dir_name();
    let slot = root.join(&name);
    let tmp = root.join(format!("{name}.tmp"));
    let previous = root.join(format!("{name}.prev"));
    let mut world = 0;
    let mut game = 0;
    for &(file, bytes) in files {
        match file {
            "save.txt" if world == 0 && !bytes.is_empty() => world = bytes.len(),
            "nvf.json" if game == 0 && !bytes.is_empty() => game = bytes.len(),
            _ => return Err(std::io::Error::other("invalid save payload")),
        }
    }
    if game > MAX_GAME_BYTES {
        return Err(std::io::Error::other("game snapshot exceeds 16 MiB"));
    }
    if world == 0 || world > MAX_WORLD_BYTES {
        return Err(std::io::Error::other("missing or oversized world snapshot"));
    }
    let mut sums = [0u32; 2];
    for &(file, bytes) in files {
        sums[usize::from(file == "nvf.json")] = crc32fast::hash(bytes);
    }
    let fields = meta.to_text();
    let info = format!("sizes {world} {game}\ncrc32 {:08x} {:08x} {:08x}\n{fields}",
        sums[0], sums[1], crc32fast::hash(fields.as_bytes()));
    if info.len() > 16384 {
        return Err(std::io::Error::other("missing world or excessive save metadata"));
    }
    std::fs::create_dir_all(root)?;
    recover(root, &name)?;
    match destination {
        Destination::New if slot.try_exists()? => return Err(std::io::Error::other("save already exists")),
        Destination::Selected(old) if slot != old.dir || old.current().is_none() =>
            return Err(std::io::Error::other("selected save changed")),
        Destination::Any if slot.try_exists()? && !recognized(&slot) =>
            return Err(std::io::Error::other("unrecognized save directory")),
        _ => {}
    }
    // A legacy world-only save must never overwrite a paired save.
    if game == 0 && slot.join("nvf.json").try_exists()? {
        return Err(std::io::Error::other("missing game snapshot"));
    }
    std::fs::create_dir(&tmp)?;
    for (file, bytes) in files {
        std::fs::write(tmp.join(file), bytes)?;
    }
    std::fs::write(tmp.join("info.part"), info)?;
    std::fs::rename(tmp.join("info.part"), tmp.join("info.txt"))?;
    promote(&slot, &tmp, &previous)?;
    Ok(slot)
}

/// Takes the single save of before the slots (`save.txt` and `nvf_save.json` in `data`)
/// into the autosave slot, once, with `meta` (its kind made Auto). True when taken.
pub fn migrate(root: &Path, data: &Path, meta: Meta) -> bool {
    let (old_save, old_game) = (data.join("save.txt"), data.join("nvf_save.json"));
    if !list(root).is_empty() || !old_save.exists() {
        return false;
    }
    let Ok(save) = std::fs::read(&old_save) else { return false };
    let game = match std::fs::read(&old_game) {
        Ok(game) => Some(game),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return false,
    };
    let mut files: Vec<(&str, &[u8])> = vec![("save.txt", &save)];
    if let Some(g) = &game {
        files.push(("nvf.json", g));
    }
    let meta = Meta { kind: Kind::Auto, ..meta };
    if write(root, &meta, &files).is_err() {
        return false;
    }
    let _ = std::fs::rename(&old_save, data.join("save_before_slots.txt"));
    if game.is_some() {
        let _ = std::fs::rename(&old_game, data.join("nvf_save_before_slots.json"));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_travels_save_is_due_when_the_place_is_whole() {
        let mut a = super::AutoSaves::default();
        assert!(!a.arrived() && !a.tick(0.1, false, true), "none asked for");
        a.queue();
        assert!(!a.tick(0.1, false, true), "not yet");
        assert!(a.arrived() && !a.tick(0.0, false, false), "due, but not while it may not");
        assert!(a.tick(0.0, false, true));
        assert!(!a.arrived() && !a.tick(0.1, false, true), "once");
    }

    #[test]
    fn event_waits_for_permission_and_multiple_requests_coalesce() {
        let mut saves = AutoSaves::default();
        assert!(!saves.tick(120.0, false, true));
        saves.queue();
        assert!(!saves.tick(0.5, false, true));
        saves.queue();
        assert!(!saves.tick(0.5, false, false));
        assert!(saves.tick(0.01, false, true));
        assert!(!saves.tick(120.0, false, true));
    }

    #[test]
    fn minute_timer_can_be_toggled_without_losing_travel() {
        let mut saves = AutoSaves::default();
        assert!(!saves.tick(59.0, true, true));
        assert!(!saves.tick(1.0, true, false));
        assert!(saves.tick(0.01, true, true));
        assert!(!saves.tick(59.0, true, true));
        saves.queue();
        assert!(saves.tick(1.0, false, true));
        assert!(!saves.tick(1.0, true, true));
    }

    fn tmp_root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv_saves_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn meta(kind: Kind, written: u64) -> Meta {
        Meta { kind, name: "Courier".into(), level: 3, place: "Goodsprings".into(), hour: 10.25, played: 3725.0, written, plugins: vec!["FalloutNV.esm".into(), "Some Mod.esp".into()] }
    }

    #[test]
    fn completion_tracks_queued_failed_and_abandoned_workers() {
        let mut pending = PendingWrite::default();
        let mut queued = None;
        let manual = Kind::Manual(9);
        assert!(pending.start(manual, || false, |job| queued = Some(job)));
        assert_eq!(pending.poll(), None);
        assert!(pending.busy());
        assert!(!pending.start(Kind::Auto, || true, |_| panic!("second save dispatched")));
        queued.unwrap()();
        assert_eq!(pending.poll(), Some((manual, false)));
        assert_eq!(pending.poll(), None);
        assert!(pending.start(manual, || true, drop));
        assert_eq!(pending.poll(), Some((manual, false)));
        assert!(pending.start(Kind::Auto, || true, |job| { std::thread::spawn(job); }));
        assert_eq!(pending.wait(), Some((Kind::Auto, true)));
        assert!(!pending.busy());
    }

    #[test]
    fn unrelated_folders_survive_writes() {
        let root = tmp_root("foreign");
        let dir = root.join("save0001");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("notes"), "keep").unwrap();
        assert!(write(&root, &meta(Kind::Manual(1), 1), &[("save.txt", b"a")]).is_err());
        assert_eq!(next_number(&root), 2);
        assert!(dir.join("notes").exists());
    }

    #[test]
    fn unrelated_tmp_survives_recovery() {
        let root = tmp_root("foreign_tmp");
        let tmp = root.join("auto.tmp");
        std::fs::create_dir(&tmp).unwrap();
        std::fs::write(tmp.join("notes"), "keep").unwrap();
        assert!(list(&root).is_empty());
        assert!(tmp.join("notes").exists());
    }

    #[test]
    fn renamed_slot_cannot_authorize_another_overwrite_or_deletion() {
        let root = tmp_root("renamed");
        let dir = write(&root, &meta(Kind::Auto, 1), &[("save.txt", b"a")]).unwrap();
        let other = root.join("save0001");
        std::fs::rename(dir, &other).unwrap();
        assert!(list(&root).is_empty());
        assert!(delete(&root, &Slot { dir: other, checksums: None, meta: meta(Kind::Manual(1), 1) }).is_err());
    }

    #[test]
    fn oversized_game_never_replaces_a_readable_slot() {
        let root = tmp_root("large");
        let m = meta(Kind::Auto, 1);
        let dir = write(&root, &m, &[("save.txt", b"first"), ("nvf.json", b"{}")]).unwrap();
        let large = vec![0; MAX_GAME_BYTES + 1];
        assert!(write(&root, &m, &[("save.txt", b"second"), ("nvf.json", &large)]).is_err());
        assert_eq!(std::fs::read(dir.join("save.txt")).unwrap(), b"first");
    }

    #[test]
    fn only_a_world_only_save_can_load_without_game_data() {
        let root = tmp_root("missing_game");
        write(&root, &meta(Kind::Auto, 1), &[("save.txt", b"a")]).unwrap();
        let old = list(&root).pop().unwrap();
        assert_eq!(old.checked_game_file().unwrap(), None);
        write(&root, &meta(Kind::Auto, 2), &[("save.txt", b"b"), ("nvf.json", b"{}")]).unwrap();
        assert!(old.checked_game_file().is_err());
        assert!(delete(&root, &old).is_err());
        let current = list(&root).pop().unwrap();
        assert_eq!(current.checked_game_file().unwrap(), Some(current.game_file()));
        std::fs::rename(current.game_file(), root.join("lost")).unwrap();
        assert!(current.checked_game_file().is_err());
    }

    #[test]
    fn new_save_refuses_a_slot_recovered_after_menu_open() {
        let root = tmp_root("stale");
        let m = meta(Kind::Manual(next_number(&root)), 1);
        let dir = create(&root, &m, &[("save.txt", b"first")]).unwrap();
        std::fs::rename(&dir, root.join("save0001.tmp")).unwrap();
        assert!(create(&root, &m, &[("save.txt", b"second")]).is_err());
        assert_eq!(std::fs::read(dir.join("save.txt")).unwrap(), b"first");
    }

    #[test]
    fn numbering_wraps_to_a_free_slot() {
        let root = tmp_root("wrap");
        for n in [1, u32::MAX] {
            write(&root, &meta(Kind::Manual(n), 1), &[("save.txt", b"a")]).unwrap();
        }
        assert_eq!(next_number(&root), 2);
    }

    #[test]
    fn migration_requires_readable_game_when_present() {
        let root = tmp_root("badmig");
        let data = tmp_root("badmig_data");
        std::fs::write(data.join("save.txt"), b"a").unwrap();
        std::fs::create_dir(data.join("nvf_save.json")).unwrap();
        assert!(!migrate(&root, &data, meta(Kind::Auto, 1)));
        assert!(data.join("save.txt").exists() && list(&root).is_empty());
    }

    #[test]
    fn slots_are_listed_newest_first_and_numbered_on() {
        let root = tmp_root("list");
        write(&root, &meta(Kind::Manual(1), 100), &[("save.txt", b"a"), ("nvf.json", b"{}")]).unwrap();
        write(&root, &meta(Kind::Auto, 300), &[("save.txt", b"b")]).unwrap();
        write(&root, &meta(Kind::Manual(2), 200), &[("save.txt", b"c")]).unwrap();
        let l = list(&root);
        assert_eq!(l.iter().map(|s| s.meta.kind).collect::<Vec<_>>(), vec![Kind::Auto, Kind::Manual(2), Kind::Manual(1)]);
        assert_eq!(next_number(&root), 3);
        assert_eq!(std::fs::read(l[2].game_file()).unwrap(), b"{}");
        // The autosave written again replaces itself.
        write(&root, &meta(Kind::Auto, 400), &[("save.txt", b"d")]).unwrap();
        let l = list(&root);
        assert_eq!(l.len(), 3);
        assert_eq!(std::fs::read(l[0].save_file()).unwrap(), b"d");
        assert_eq!((l[0].meta.played_text(), l[0].meta.hour_text()), ("1:02".to_string(), "10:15".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn interrupted_replacement_keeps_matching_world_game_and_metadata() {
        for phase in 0..=3 {
            let root = tmp_root(&format!("rotate_{phase}"));
            let old = write(&root, &meta(Kind::Quick, 100), &[("save.txt", b"before"), ("nvf.json", b"[1]")]).unwrap();
            let next = write(&root.join("prepare"), &meta(Kind::Quick, 200), &[("save.txt", b"after"), ("nvf.json", b"[2]")]).unwrap();
            let tmp = root.join("quick.tmp");
            std::fs::rename(next, &tmp).unwrap();
            if phase == 0 {
                std::fs::rename(tmp.join("info.txt"), tmp.join("info.part")).unwrap();
            }
            if phase >= 2 {
                std::fs::rename(&old, root.join("quick.prev")).unwrap();
            }
            if phase == 3 {
                std::fs::rename(&tmp, &old).unwrap();
            }
            for _ in 0..2 {
                let slots = list(&root);
                assert_eq!(slots.len(), 1);
                let slot = &slots[0];
                assert_eq!(slot.meta.written, if phase == 0 { 100 } else { 200 });
                let expected: &[u8] = if phase == 0 { b"before" } else { b"after" };
                assert_eq!(std::fs::read(slot.save_file()).unwrap(), expected);
                assert_eq!(std::fs::read(slot.game_file()).unwrap(), if phase == 0 { b"[1]" } else { b"[2]" });
            }
        }
    }

    #[test]
    fn damaged_pending_saves_cannot_replace_the_previous_pair() {
        for damage in ["metadata", "world", "game", "missing"] {
            let root = tmp_root(damage);
            let dir = write(&root, &meta(Kind::Auto, 10), &[("save.txt", b"world"), ("nvf.json", b"[1]")]).unwrap();
            let tmp = root.join("auto.tmp");
            std::fs::create_dir(&tmp).unwrap();
            std::fs::copy(dir.join("info.txt"), tmp.join("info.txt")).unwrap();
            std::fs::write(tmp.join("save.txt"), if damage == "world" { "w" } else { "other" }).unwrap();
            if damage != "missing" {
                std::fs::write(tmp.join("nvf.json"), if damage == "game" { "[" } else { "[2]" }).unwrap();
            }
            if damage == "metadata" {
                std::fs::write(tmp.join("info.txt"), "kind auto\nname incomplete\n").unwrap();
            }
            let slots = list(&root);
            assert_eq!(slots.len(), 1);
            assert_eq!(std::fs::read(slots[0].save_file()).unwrap(), b"world");
            assert_eq!(std::fs::read(slots[0].game_file()).unwrap(), b"[1]");
            assert!(write(&root, &meta(Kind::Auto, 20), &[("save.txt", b"unpaired")]).is_err());
            assert!(write(&root, &meta(Kind::Auto, 30), &[("save.txt", b"new"), ("nvf.json", b"[3]")]).is_ok());
            assert_eq!(list(&root)[0].meta.written, 30);
        }
    }

    #[test]
    fn same_second_replacement_is_a_different_selection() {
        let root = tmp_root("same_second");
        let m = meta(Kind::Quick, 1);
        let world = b"newvitas save 1\nplace W00000001\npos 1 2 3\n";
        write(&root, &m, &[("nvf.json", b"[1]"), ("save.txt", world)]).unwrap();
        let first = list(&root).pop().unwrap();
        assert!(first.read_world().is_some());
        write(&root, &m, &[("save.txt", world), ("nvf.json", b"[2]")]).unwrap();
        assert!(first.checked_game_file().is_err());
        assert!(delete(&root, &first).is_err());
        assert!(replace(&root, &m, &[("save.txt", world), ("nvf.json", b"[3]")], &first).is_err());
        let next = list(&root).pop().unwrap();
        assert_eq!(read_game_bytes(&next.game_file(), next.game_checksum()).unwrap(), b"[2]");
        std::fs::write(next.game_file(), b"[1]").unwrap();
        assert!(read_game_bytes(&next.game_file(), next.game_checksum()).is_err());
        let changed = b"newvitas save 1\nplace W00000001\npos 9 2 3\n";
        std::fs::write(next.save_file(), changed).unwrap();
        assert!(next.read_world().is_none());
        // A sizes-only save from the previous build still reads.
        std::fs::write(next.dir.join("info.txt"), format!("sizes {} 3\n{}", changed.len(), m.to_text())).unwrap();
        let old_format = list(&root).pop().unwrap();
        assert!(old_format.read_world().is_some());
        assert_eq!(old_format.game_checksum(), None);
    }

    #[test]
    fn same_length_corruption_cannot_replace_the_last_good_pair() {
        for file in ["save.txt", "nvf.json", "info.txt"] {
            for promoted in [false, true] {
                let root = tmp_root(&format!("mixed_{file}_{promoted}"));
                let old = write(&root, &meta(Kind::Quick, 1), &[("save.txt", b"before"), ("nvf.json", b"[1]")]).unwrap();
                let new = write(&root.join("prepare"), &meta(Kind::Quick, 2), &[("save.txt", b"after"), ("nvf.json", b"[2]")]).unwrap();
                let bad: &[u8] = if file == "save.txt" { b"other" } else { b"[1]" };
                if file == "info.txt" {
                    let info = std::fs::read_to_string(new.join(file)).unwrap();
                    assert!(info.contains("written 2"));
                    std::fs::write(new.join(file), info.replace("written 2", "written 9")).unwrap();
                } else {
                    std::fs::write(new.join(file), bad).unwrap();
                }
                if promoted {
                    std::fs::rename(&old, root.join("quick.prev")).unwrap();
                    std::fs::rename(new, &old).unwrap();
                } else {
                    std::fs::rename(new, root.join("quick.tmp")).unwrap();
                }
                let slots = list(&root);
                assert_eq!(slots.len(), 1);
                assert_eq!(slots[0].meta.written, 1);
                assert_eq!(std::fs::read(slots[0].save_file()).unwrap(), b"before");
                assert_eq!(std::fs::read(slots[0].game_file()).unwrap(), b"[1]");
            }
        }
    }

    #[test]
    fn truncated_promoted_game_recovers_the_previous_slot() {
        let root = tmp_root("promoted");
        let slot = write(&root, &meta(Kind::Quick, 10), &[("save.txt", b"before"), ("nvf.json", b"[1]")]).unwrap();
        let other = write(&root.join("prepare"), &meta(Kind::Quick, 20), &[("save.txt", b"after"), ("nvf.json", b"[2]")]).unwrap();
        std::fs::rename(&slot, root.join("quick.prev")).unwrap();
        std::fs::rename(other, &slot).unwrap();
        std::fs::write(slot.join("nvf.json"), b"[").unwrap();
        let slots = list(&root);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].meta.written, 10);
        assert_eq!(std::fs::read(slots[0].save_file()).unwrap(), b"before");
        assert_eq!(std::fs::read(slots[0].game_file()).unwrap(), b"[1]");
    }

    #[test]
    fn failed_promotion_rolls_the_slot_back_and_ignores_foreign_directories() {
        let root = tmp_root("rollback");
        let slot = write(&root, &meta(Kind::Auto, 1), &[("save.txt", b"good")]).unwrap();
        assert!(promote(&slot, &root.join("absent"), &root.join("auto.prev")).is_err());
        let foreign = root.join("notes.tmp");
        std::fs::create_dir(&foreign).unwrap();
        assert_eq!(list(&root).len(), 1);
        assert!(foreign.is_dir());
        assert_eq!(std::fs::read(slot.join("save.txt")).unwrap(), b"good");
    }

    #[test]
    fn a_save_cut_short_leaves_the_last_good_one() {
        let root = tmp_root("cut");
        write(&root, &meta(Kind::Quick, 100), &[("save.txt", b"good")]).unwrap();
        // Cut before its info: the half-written one goes, the old one stays.
        std::fs::create_dir_all(root.join("quick.tmp")).unwrap();
        std::fs::write(root.join("quick.tmp").join("save.txt"), b"half").unwrap();
        let l = list(&root);
        assert_eq!(std::fs::read(l[0].save_file()).unwrap(), b"good");
        assert!(!root.join("quick.tmp").exists());
        // Cut after its info, between the swap's two steps: the new one is taken up.
        std::fs::create_dir_all(root.join("quick.tmp")).unwrap();
        std::fs::write(root.join("quick.tmp").join("save.txt"), b"new").unwrap();
        std::fs::write(root.join("quick.tmp").join("info.txt"), meta(Kind::Quick, 200).to_text()).unwrap();
        std::fs::remove_dir_all(root.join("quick")).unwrap();
        let l = list(&root);
        assert_eq!(std::fs::read(l[0].save_file()).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_old_single_save_becomes_the_autosave() {
        let root = tmp_root("mig");
        let data = tmp_root("mig_data");
        std::fs::write(data.join("save.txt"), b"old save").unwrap();
        std::fs::write(data.join("nvf_save.json"), b"{\"g\":1}").unwrap();
        assert!(migrate(&root, &data, meta(Kind::Manual(9), 50)));
        let l = list(&root);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].meta.kind, Kind::Auto);
        assert_eq!(std::fs::read(l[0].game_file()).unwrap(), b"{\"g\":1}");
        assert!(!data.join("save.txt").exists());
        assert!(!migrate(&root, &data, meta(Kind::Auto, 60)), "once");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn the_save_page_lists_numbered_saves_and_deletes_one() {
        let root = std::env::temp_dir().join(format!("nvv_saves_page_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let meta = |kind, written| Meta { kind, name: "Courier".into(), level: 1, place: "Goodsprings".into(), hour: 12.0, played: 60.0, written, plugins: Vec::new() };
        write(&root, &meta(Kind::Auto, 30), &[("save.txt", b"x")]).unwrap();
        write(&root, &meta(Kind::Manual(1), 10), &[("save.txt", b"x")]).unwrap();
        write(&root, &meta(Kind::Manual(2), 20), &[("save.txt", b"x")]).unwrap();
        let page = manual(&root);
        assert_eq!(page.iter().map(|s| s.meta.kind).collect::<Vec<_>>(), vec![Kind::Manual(2), Kind::Manual(1)], "numbered only, newest first");
        // Overwriting keeps the slot's number.
        write(&root, &meta(Kind::Manual(1), 40), &[("save.txt", b"y")]).unwrap();
        assert_eq!(manual(&root)[0].meta.kind, Kind::Manual(1));
        assert_eq!(next_number(&root), 3);
        delete(&root, &manual(&root)[0]).unwrap();
        assert_eq!(manual(&root).len(), 1);
        assert_eq!(list(&root).len(), 2, "the autosave stays");
        let outside = Slot { dir: std::env::temp_dir(), checksums: None, meta: meta(Kind::Manual(9), 0) };
        assert!(delete(&root, &outside).is_err(), "only a slot of the saves folder");
        let _ = std::fs::remove_dir_all(&root);
    }
}
