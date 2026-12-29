//! Taking a player's mods in: a folder, a downloaded .zip, .7z or .rar, or a plugin or archive on its own. Each
//! becomes one folder laid out as the game's Data (fnv_vfs::layers); the game's own folder is never written.
//!
//! A .zip is unpacked here (unzip.rs), .7z and .rar with the `tar` Windows 10 and later have, into a folder of
//! their own named after the file's size and time, so an unchanged one is not unpacked again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a Data folder's own subfolders are called: a mod folder with one of these is laid out as Data.
const DATA_FOLDERS: [&str; 10] = ["meshes", "textures", "sound", "music", "menus", "fonts", "interface", "lodsettings", "shaders", "nvse"];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Mod {
    /// The file or folder it was, as it is called in the mods folder.
    pub from: String,
    /// As shown to the player: the file's or folder's name without its ending.
    pub name: String,
    /// The folder laid out as Data.
    pub root: PathBuf,
    /// Its plugins' file names (.esm, .esp), by name.
    pub plugins: Vec<String>,
    /// What the player should know: parts the Vita can not run.
    pub notes: Vec<String>,
}

fn ending(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn is_packed(p: &Path) -> bool {
    matches!(ending(p).as_str(), "zip" | "7z" | "rar")
}

fn is_data_file(p: &Path) -> bool {
    matches!(ending(p).as_str(), "esm" | "esp" | "bsa")
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()));
    v
}

pub fn name_of(p: &Path) -> String {
    let whole = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if p.is_file() { p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(whole) } else { whole }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The name a file or folder of the mods folder goes by on the Vita and in the window.
pub fn shown_name(file: &str) -> String {
    let p = Path::new(file);
    plain_name(&if is_packed(p) || is_data_file(p) { p.file_stem().unwrap_or_default().to_string_lossy() } else { file.into() })
}

/// The player's choices for a mod whose installer offers some (written when it is first cooked).
pub fn choices_file(source: &Path) -> PathBuf {
    source.with_file_name(format!("{}.choices.txt", name_of(source)))
}

/// What the last cook had to say of a mod: why it was left out, or what of it the Vita can not run.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Word {
    pub from: String,
    pub left: bool,
    pub text: String,
}

/// Of one that should have cooked and did not.
pub const FAILED: &str = "it did not cook. The log says why.";

impl Mod {
    /// Its notes as the window says them, which has a button for an installer's choices.
    pub fn for_the_window(&self) -> String {
        let notes: Vec<&str> = self.notes.iter().map(|n| n.split(". Change them in ").next().unwrap_or(n)).collect();
        let more = if self.notes.iter().any(|n| n.contains(". Change them in ")) { " Press Mod options to change that, then cook again." } else { "" };
        format!("{}.{more}", notes.join("; "))
    }
}

/// Where that is kept, in the mods folder's own work folder: a line a mod, with the time of its file.
const WORDS: &str = "said.txt";

/// When it was last changed, its installer's choices with it.
fn changed(source: &Path) -> u64 {
    let when = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
    when(source).unwrap_or(0).max(when(&choices_file(source)).unwrap_or(0))
}

/// Keeps the words on the mods of this run; those on mods that were not in it stay.
pub fn keep_words(folder: &Path, ran: &[String], words: &[Word]) {
    let file = folder.join(crate::layer::WORK).join(WORDS);
    let had = std::fs::read_to_string(&file).unwrap_or_default();
    let mut text: String = had.lines().filter(|l| !ran.iter().any(|r| l.split('\t').next() == Some(r))).map(|l| format!("{l}\n")).collect();
    for w in words {
        text += &format!("{}\t{}\t{}\t{}\n", w.from, changed(&folder.join(&w.from)), if w.left { "left" } else { "note" }, w.text.replace(['\t', '\r', '\n'], " ").trim());
    }
    if text != had {
        let _ = std::fs::create_dir_all(folder.join(crate::layer::WORK)).and_then(|()| std::fs::write(&file, text));
    }
}

/// The words kept on the mods that are as they were then.
pub fn words(folder: &Path) -> Vec<Word> {
    let text = std::fs::read_to_string(folder.join(crate::layer::WORK).join(WORDS)).unwrap_or_default();
    let word = |l: &str| {
        let v: Vec<&str> = l.splitn(4, '\t').collect();
        let [from, when, kind, text] = v[..] else { return None };
        (when.parse() == Ok(changed(&folder.join(from)))).then(|| Word { from: from.into(), left: kind == "left", text: text.into() })
    };
    text.lines().filter_map(word).collect()
}

/// Whether the mods cooked, `names` in their order, stand together in `ours` too: as one folder of all, or as one of
/// them that needed all the others.
pub fn all_together(ours: &Path, names: &[String], id: Option<&str>) -> bool {
    names.len() < 2 || entries(ours).iter().any(|d| nvv_cooked::files::about(d, id).is_some_and(|(a, fits)| fits && a.mods == names))
}

/// What lies in the player's mods folder, each entry one mod, by name (a number before the name orders them).
/// Files that are no mod (a readme, order.txt) are passed over.
pub fn sources(folder: &Path) -> Vec<PathBuf> {
    entries(folder).into_iter().filter(|p| p.is_dir() && p.file_name().is_none_or(|n| n != crate::layer::WORK) || is_packed(p) || is_data_file(p)).collect()
}

/// The folder laid out as Data in `top`: `top` itself, a `Data` folder in it, or down a chain of folders that
/// hold only one other (as many downloads are packed).
pub fn data_root(top: &Path) -> Option<PathBuf> {
    let mut at = top.to_path_buf();
    for _ in 0..6 {
        let inside = entries(&at);
        let folder = |n: &str| inside.iter().find(|p| p.is_dir() && p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n)));
        if inside.iter().any(|p| p.is_file() && is_data_file(p)) || DATA_FOLDERS.iter().any(|n| folder(n).is_some()) {
            return Some(at);
        }
        if let Some(d) = folder("Data") {
            at = d.clone();
            continue;
        }
        let mut folders = inside.iter().filter(|p| p.is_dir() && !p.file_name().is_some_and(|f| f.eq_ignore_ascii_case("fomod")));
        match (folders.next(), folders.next()) {
            (Some(one), None) => at = one.clone(),
            _ => return None,
        }
    }
    None
}

/// Every file under `dir`, relative to it, lower case with `/`.
fn all_files(dir: &Path) -> Vec<String> {
    let (mut out, mut stack) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = stack.pop() {
        for p in entries(&d) {
            // A link could lead back up; a mod has none of its own.
            if p.is_symlink() {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(r) = p.strip_prefix(dir) {
                out.push(r.to_string_lossy().replace('\\', "/").to_ascii_lowercase());
            }
        }
    }
    out
}

/// What of a mod's files the Vita can not run, in the player's words.
fn notes(files: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if files.iter().any(|f| f.ends_with(".dll")) {
        out.push("it brings PC program files (.dll, for NVSE or ENB): those cannot run on the Vita".to_string());
    }
    if files.iter().any(|f| f.starts_with("nvse/plugins/scripts/")) {
        out.push("it brings NVSE script files: those are not run on the Vita".to_string());
    }
    if files.iter().any(|f| f.starts_with("menus/") && f.ends_with(".xml")) {
        out.push("it changes the PC's menus (.xml): the Vita has menus of its own".to_string());
    }
    out
}

/// Takes one `source` in; `unpacked` is where packed ones are opened, `own` the game's plugins.
pub fn take(source: &Path, unpacked: &Path, own: &[&str]) -> Result<Mod, String> {
    let name = name_of(source);
    let mut chosen = None;
    let root = if source.is_dir() || is_packed(source) {
        let top = if source.is_dir() { source.to_path_buf() } else { unpack(source, unpacked)? };
        // One with an installer: what it recommends, or the player's own choices beside the mod.
        // (Named with its ending: `A.zip` and a folder `A` are two mods.)
        let whole = source.file_name().unwrap_or_default().to_string_lossy();
        let safe: String = whole.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
        let installed = unpacked.join(format!("{} installed", safe.trim()));
        let choices = choices_file(source);
        match crate::fomod::install(&top, &installed, &choices, own) {
            Some(taken) => {
                chosen = Some((taken.map_err(|e| format!("{name}: {e}"))?, choices));
                data_root(&installed)
            }
            None => data_root(&top),
        }
    } else if is_data_file(source) {
        // A file on its own: a folder with only its like-named fellows, so that a whole Downloads folder is
        // not taken for a mod.
        Some(beside(source, unpacked)?)
    } else {
        return Err(format!("{name}: not a mod (a folder, .zip, .7z, .rar, .esp, .esm or .bsa)"));
    };
    let Some(root) = root else {
        return Err(match source.is_dir() || is_packed(source) {
            true => format!("{name}: no plugin, archive or game folder (meshes, textures, sound ...) found where the game would look; it may hold several versions: put the one you want in the mods folder"),
            false => name,
        });
    };
    let files = all_files(&root);
    let plugins = entries(&root)
        .iter()
        .filter(|p| p.is_file() && matches!(ending(p).as_str(), "esm" | "esp"))
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .collect();
    let mut notes = notes(&files);
    if let Some((taken, choices)) = chosen.filter(|c| !c.0.is_empty()) {
        notes.push(format!("its installer offers choices; taken: {}. Change them in {}", taken.join(", "), choices.display()));
    }
    Ok(Mod { from: file_name(source), name: plain_name(&name), root, plugins, notes })
}

/// A download's name as people say it: without the numbers a mod site puts behind it (`Mod v1_1-39651-1-1`: the
/// mod's number, its version, a time) and without the version. The next version lands in the same folder.
pub fn plain_name(name: &str) -> String {
    let parts: Vec<&str> = name.split('-').collect();
    let number = |p: &str| p.len() >= 3 && p.bytes().all(|b| b.is_ascii_digit());
    let short = |p: &str| !p.is_empty() && !p.contains(' ');
    let end = (1..parts.len()).find(|&i| number(parts[i]) && parts[i..].iter().all(|p| short(p))).unwrap_or(parts.len());
    let whole = parts[..end].join("-");
    let mut words: Vec<&str> = whole.split(' ').filter(|w| !w.is_empty()).collect();
    let version = |w: &str| {
        let n = w.strip_prefix(['v', 'V']).unwrap_or(w);
        n.starts_with(|c: char| c.is_ascii_digit()) && n.chars().all(|c| c.is_ascii_digit() || "._".contains(c)) && (n.len() < w.len() || n.contains(['.', '_']))
    };
    while words.len() > 1 && words.last().is_some_and(|w| version(w)) {
        words.pop();
    }
    // As a folder on the card: no leading dot, none at the end (Windows drops it), not too long.
    let out: String = words.join(" ").chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c }).take(60).collect();
    let out = out.trim_matches([' ', '.', '_', '-']).to_string();
    if out.is_empty() { "Mod".to_string() } else { out }
}

/// How many bytes the mod at `source` takes on the Vita: None when it is not cooked yet into `ours` for the
/// game's cook in `out`, or has been changed since.
pub fn cooked_size(source: &Path, ours: &Path, out: &Path) -> Option<u64> {
    let dir = ours.join(plain_name(&name_of(source)));
    let id = std::fs::read_to_string(out.join(nvv_cooked::files::COOK_ID_FILE)).ok()?;
    let (about, fits) = nvv_cooked::files::about(&dir, Some(id.trim()))?;
    let when = std::fs::metadata(dir.join(nvv_cooked::files::LAYER_FILE)).and_then(|m| m.modified()).ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    (fits && changed(source) <= when).then_some(about.size.max(1))
}

/// The folder of all the player's mods together.
pub const TOGETHER: &str = "All together";
/// The folder of the mods installed in the game's own folder.
pub const INSTALLED: &str = "From the game folder";

/// Gives each mod a name of its own, as each has a folder of its own.
pub fn name_apart(mods: &mut [Mod]) {
    let mut had: HashSet<String> = [TOGETHER, INSTALLED, crate::layer::WORK].map(str::to_lowercase).into();
    for m in mods {
        let plain = m.name.clone();
        let mut n = 1;
        while !had.insert(m.name.to_lowercase()) {
            n += 1;
            m.name = format!("{plain} {n}");
        }
    }
}

/// Each mod to be cooked by itself, with those of the others whose plugins it needs. Second: those that cannot be,
/// and why.
pub fn alone(mods: &[Mod], data: &Path, own: &[&str]) -> (Vec<Set>, Vec<(String, String)>) {
    let (mut sets, mut out) = (Vec::new(), Vec::new());
    for (i, m) in mods.iter().enumerate() {
        let mut with = vec![i];
        let set = loop {
            let these: Vec<Mod> = mods.iter().enumerate().filter(|(j, _)| with.contains(j)).map(|(_, m)| m.clone()).collect();
            let set = Set::new(m.name.clone(), m.name.clone(), these, &[], data, own);
            let brings = |p: &str| mods.iter().position(|o| o.plugins.iter().any(|q| q.eq_ignore_ascii_case(p)));
            let more: Vec<usize> = set.lacking.iter().flat_map(|(_, l)| l.split(", ")).filter_map(brings).filter(|j| !with.contains(j)).collect();
            if more.is_empty() {
                break set;
            }
            with.extend(more);
        };
        // None of its plugins can be loaded: what else it brings is theirs.
        if !m.plugins.is_empty() && m.plugins.iter().all(|p| set.lacking.iter().any(|l| l.0.eq_ignore_ascii_case(p))) {
            let needs: Vec<&str> = set.lacking.iter().filter(|l| m.plugins.iter().any(|p| p.eq_ignore_ascii_case(&l.0))).map(|l| l.1.as_str()).collect();
            out.push((m.name.clone(), format!("it needs {}, which is not here", needs.join(", "))));
            continue;
        }
        sets.push(set);
    }
    (sets, out)
}

/// All of `mods` as one, when there are several (with those in the game's folder counted as one).
pub fn together(mods: Vec<Mod>, installed: &[String], data: &Path, own: &[&str]) -> Option<Set> {
    let mut names: Vec<String> = mods.iter().map(|m| m.name.clone()).collect();
    names.extend((!installed.is_empty()).then(|| INSTALLED.to_string()));
    let title = match names.len() {
        0 | 1 => return None,
        2 => names.join(" + "),
        n => format!("All {n} mods together"),
    };
    Some(Set::new(TOGETHER.to_string(), title, mods, installed, data, own))
}

/// A folder name for what `source` holds now: another size or time gives another.
fn stamp(source: &Path) -> Result<String, String> {
    let m = std::fs::metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let secs = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let safe: String = name_of(source).chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' }).take(60).collect();
    Ok(format!("{} {:x}-{:x}", safe.trim(), m.len(), secs))
}

fn unpack(source: &Path, unpacked: &Path) -> Result<PathBuf, String> {
    let dir = unpacked.join(stamp(source)?);
    let done = dir.with_extension("whole");
    if done.is_file() && dir.is_dir() {
        return Ok(dir);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let failed = |why: &str| format!("{}: could not be unpacked ({why}); unpack it yourself and give the folder", name_of(source));
    if ending(source) != "zip" || !crate::unzip::unpack(source, &dir).map_err(|e| failed(&e))? {
        with_tar(source, &dir).map_err(|e| failed(&e))?;
    }
    std::fs::write(&done, "").map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Unpacks `source` into `dir` with Windows' `tar`, which opens no archive whose path has letters the PC's code
/// page lacks: it is given a plain name beside `dir` and named from within.
fn with_tar(source: &Path, dir: &Path) -> Result<(), String> {
    let plain = format!("opening-{}.{}", std::process::id(), ending(source));
    let link = dir.with_file_name(&plain);
    let _ = std::fs::remove_file(&link);
    if std::fs::hard_link(source, &link).is_err() {
        std::fs::copy(source, &link).map_err(|e| e.to_string())?;
    }
    let windows = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).filter(|p| p.is_file());
    let tar = windows.unwrap_or_else(|| PathBuf::from("tar"));
    // bsdtar leaves out names that lead outside the folder (no -P).
    let got = crate::quiet(&mut Command::new(&tar)).arg("-xf").arg(format!("../{plain}")).current_dir(dir).output();
    let _ = std::fs::remove_file(&link);
    let got = got.map_err(|e| format!("Windows' tar did not start: {e}"))?;
    let said = String::from_utf8_lossy(&got.stderr);
    if got.status.success() || only_names(&said) {
        return Ok(());
    }
    Err(said.lines().next().unwrap_or("no reason given").trim().to_string())
}

/// Whether all `tar` complains of are files whose names it could not write (a readme in other letters): the
/// game's own files have plain names, so the mod is whole without them.
fn only_names(said: &str) -> bool {
    let mut lines = said.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains("Error exit delayed")).peekable();
    lines.peek().is_some() && lines.all(|l| l.contains("unreadable filename") || l.contains("athname can't be converted") || l.contains("athname cannot be converted"))
}

/// A plugin or archive given on its own, with the archives that go with its plugin, linked (else copied) into a
/// folder of their own.
fn beside(source: &Path, unpacked: &Path) -> Result<PathBuf, String> {
    let dir = unpacked.join(stamp(source)?);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stem = name_of(source).to_ascii_lowercase();
    let mine = |p: &PathBuf| {
        let n = p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        p.as_path() == source || (ending(p) == "bsa" && ending(source) != "bsa" && (n == stem || n.starts_with(&format!("{stem} - "))))
    };
    for p in entries(source.parent().unwrap_or(Path::new("."))).iter().filter(|p| p.is_file()).filter(|p| mine(p)) {
        let to = dir.join(p.file_name().unwrap_or_default());
        let same = std::fs::metadata(&to).ok().zip(std::fs::metadata(p).ok()).is_some_and(|(a, b)| a.len() == b.len() && a.modified().ok() >= b.modified().ok());
        if !same {
            let _ = std::fs::remove_file(&to);
            std::fs::copy(p, &to).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(dir)
}

/// A plugin as its header describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    pub master: bool,
    pub needs: Vec<String>,
}

pub fn header(path: &Path) -> Result<Header, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 24];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    if &head[..4] != b"TES4" {
        return Err("not a Fallout: New Vegas plugin".into());
    }
    let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let mut body = Vec::new();
    f.take(u64::from(word(4))).read_to_end(&mut body).map_err(|e| e.to_string())?;
    let (mut needs, mut p) = (Vec::new(), 0);
    while p + 6 <= body.len() {
        let n = usize::from(u16::from_le_bytes([body[p + 4], body[p + 5]]));
        let end = (p + 6 + n).min(body.len());
        if &body[p..p + 4] == b"MAST" {
            let s = body[p + 6..end].split(|b| *b == 0).next().unwrap_or_default();
            needs.push(String::from_utf8_lossy(s).into_owned());
        }
        p = end;
    }
    Ok(Header { master: word(8) & 1 != 0, needs })
}

/// `plugins` (name, header; as the player's order has them) in the order the game loads them after `base`: those
/// with the master flag first, whatever they are called (TESDataHandler sorts by the flag, not the ending: decomp
/// staging/blk_00460000_od.cpp:3490), and each after what it needs. Second: those left out, and what they lack.
pub fn load_order(base: &[&str], plugins: &[(String, Header)]) -> (Vec<String>, Vec<(String, String)>) {
    let mut have: HashSet<String> = base.iter().map(|b| b.to_ascii_lowercase()).collect();
    let mut left: Vec<&(String, Header)> = Vec::new();
    for p in plugins {
        // The same plugin from two mods is one plugin: the higher folder's file is read.
        if !have.contains(&p.0.to_ascii_lowercase()) && !left.iter().any(|l| l.0.eq_ignore_ascii_case(&p.0)) {
            left.push(p);
        }
    }
    left.sort_by_key(|p| !p.1.master);
    let mut out = Vec::new();
    while let Some(i) = left.iter().position(|p| p.1.needs.iter().all(|n| have.contains(&n.to_ascii_lowercase()))) {
        let p = left.remove(i);
        have.insert(p.0.to_ascii_lowercase());
        out.push(p.0.clone());
    }
    let lacking = left
        .iter()
        .map(|p| (p.0.clone(), p.1.needs.iter().filter(|n| !have.contains(&n.to_ascii_lowercase())).cloned().collect::<Vec<_>>().join(", ")))
        .collect();
    (out, lacking)
}

/// Written into the mods folder when the cooker makes it.
pub const README: &str = "Put your mods in this folder, just as you downloaded them (.zip, .7z, .rar), or as folders,\r\n\
or as .esp, .esm and .bsa files. Then press Cook again.\r\n\r\n\
After that, order.txt here lists them: a mod further down wins over one above it, and a\r\n\
- before a name leaves that mod out.\r\n\r\n\
What works: new items, characters, places, quests, textures, models, sounds, music.\r\n\
What cannot: anything that needs NVSE, JIP, xNVSE or ENB, which are PC programs.\r\n";

const ORDER: &str = "order.txt";

/// The mods of the folder as the window lists them, in their order: on or off, and the name.
pub fn listed(folder: &Path) -> Vec<(bool, String)> {
    let on = ordered(folder);
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let on: Vec<String> = on.iter().map(|p| name(p)).collect();
    let mut left: Vec<String> = sources(folder).iter().map(|p| name(p)).collect();
    let mut out = Vec::new();
    for l in std::fs::read_to_string(folder.join(ORDER)).unwrap_or_default().lines().map(str::trim) {
        if let Some(i) = left.iter().position(|n| n == l || l.strip_prefix('-').is_some_and(|r| r.trim() == n)) {
            let n = left.remove(i);
            out.push((on.contains(&n), n));
        }
    }
    out
}

/// What lies in the player's mods folder in the order of its `order.txt`, which is brought up to date: mods new
/// there go last.
pub fn ordered(folder: &Path) -> Vec<PathBuf> {
    let there = sources(folder);
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let old = std::fs::read_to_string(folder.join(ORDER)).unwrap_or_default();
    let (mut lines, mut on, mut left) = (Vec::new(), Vec::new(), there);
    for l in old.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        // A name may begin with a `-` itself.
        let whole = left.iter().position(|p| name(p).eq_ignore_ascii_case(l));
        let off = whole.is_none() && l.starts_with('-');
        let Some(i) = whole.or_else(|| left.iter().position(|p| name(p).eq_ignore_ascii_case(l.trim_start_matches('-').trim()))) else { continue };
        let p = left.remove(i);
        lines.push(format!("{}{}", if off { "- " } else { "" }, name(&p)));
        if !off {
            on.push(p);
        }
    }
    lines.extend(left.iter().map(|p| name(p)));
    on.extend(left);
    if !lines.is_empty() {
        let text = format!("# The mods in this folder, in order: the last one wins. A - before a name leaves it out.\r\n{}\r\n", lines.join("\r\n"));
        if text != old {
            let _ = std::fs::write(folder.join(ORDER), text);
        }
    }
    on
}

/// The plugins mods put into the game's own Data folder: those the launcher has active, else all but the game's.
pub fn in_the_games_folder(data: &Path, own: &[&str]) -> Vec<String> {
    let there: Vec<String> = entries(data)
        .iter()
        .filter(|p| p.is_file() && matches!(ending(p).as_str(), "esm" | "esp"))
        .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned())
        .filter(|n| !own.iter().any(|o| o.eq_ignore_ascii_case(n)))
        .collect();
    let active = std::env::var_os("LOCALAPPDATA").and_then(|l| std::fs::read(PathBuf::from(l).join("FalloutNV").join("plugins.txt")).ok());
    let active = active.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let listed: Vec<String> = active.lines().map(|l| l.trim().trim_start_matches('*').to_string()).filter_map(|l| there.iter().find(|t| t.eq_ignore_ascii_case(&l)).cloned()).collect();
    if listed.is_empty() { there } else { listed }
}

/// The mods cooked together.
#[derive(Debug, Default)]
pub struct Set {
    /// The folder's name, and the one shown.
    pub id: String,
    pub title: String,
    pub mods: Vec<Mod>,
    /// Their plugins in load order.
    pub order: Vec<String>,
    pub lacking: Vec<(String, String)>,
    /// Whether some of them are in the game's own folder.
    pub installed: bool,
}

impl Set {
    pub fn new(id: String, title: String, mods: Vec<Mod>, installed: &[String], data: &Path, own: &[&str]) -> Set {
        let files = installed.iter().map(|n| (n.clone(), data.join(n))).chain(mods.iter().flat_map(|m| m.plugins.iter().map(|p| (p.clone(), m.root.join(p)))));
        let (mut plugins, mut lacking) = (Vec::new(), Vec::new());
        for (name, at) in files {
            match header(&at) {
                Ok(h) => plugins.push((name, h)),
                Err(e) => lacking.push((name, format!("a file that reads ({e})"))),
            }
        }
        let (order, lacks) = load_order(own, &plugins);
        lacking.extend(lacks);
        Set { id, title, mods, order, lacking, installed: !installed.is_empty() }
    }

    /// The mods' files (lower case, `\`), in their folders and archives.
    pub fn files(&self, data: &Path) -> Vec<String> {
        let mut all: HashSet<String> = self.mods.iter().flat_map(|m| all_files(&m.root)).map(|f| f.replace('/', "\\")).collect();
        let roots: Vec<PathBuf> = self.mods.iter().map(|m| m.root.clone()).collect();
        if let Some((first, rest)) = roots.split_first() {
            all.extend(fnv_vfs::layers::open_in(first, rest, &self.order, true).paths(|_| true));
        }
        if self.installed {
            all.extend(fnv_vfs::layers::installed(data, &self.order).paths(|_| true));
        }
        all.into_iter().collect()
    }

    /// Another text whenever a file of the mods is another.
    pub fn stamp(&self, data: &Path) -> String {
        let mut out = format!("order {}\ntitle {}\n", self.order.join("|"), self.title);
        let mut note = |root: &Path, only: &dyn Fn(&str) -> bool| {
            out.push_str(&format!("in {}\n", root.display()));
            for f in all_files(root).iter().filter(|f| only(f)) {
                let m = std::fs::metadata(root.join(f)).ok();
                let time = m.as_ref().and_then(|m| m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                out.push_str(&format!("{f} {} {time}\n", m.map_or(0, |m| m.len())));
            }
        };
        for m in &self.mods {
            note(&m.root, &|_| true);
        }
        if self.installed {
            note(data, &|_| true);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(flag: u32, needs: &[&str]) -> Vec<u8> {
        let mut body = Vec::new();
        for n in needs {
            body.extend(b"MAST");
            body.extend((n.len() as u16 + 1).to_le_bytes());
            body.extend(n.as_bytes());
            body.push(0);
        }
        let mut b = b"TES4".to_vec();
        b.extend((body.len() as u32).to_le_bytes());
        b.extend(flag.to_le_bytes());
        b.extend([0; 12]);
        b.extend(body);
        b
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_cooked_mod_tells_its_size_until_it_or_the_game_changes() {
        let d = folder("size");
        let (source, ours, out) = (d.join("mods/Big Guns v1_1-39651-1-1.zip"), d.join("cooked-mods"), d.join("cooked"));
        put(source.clone(), b"zip");
        put(out.join("cook-id.txt"), b"ab12\n");
        assert_eq!(cooked_size(&source, &ours, &out), None);
        put(ours.join("Big Guns/layer.txt"), b"NVL1\nbase ab12\nname Big Guns\nmod Big Guns\nsize 20\n");
        assert_eq!(cooked_size(&source, &ours, &out), Some(20));
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&source).unwrap().set_modified(later).unwrap();
        assert_eq!(cooked_size(&source, &ours, &out), None, "the mod is newer than its cook");
        put(ours.join("Big Guns/layer.txt"), b"NVL1\nbase 9999\nname Big Guns\nmod Big Guns\nsize 20\n");
        assert_eq!(cooked_size(&source, &ours, &out), None, "cooked over another game");
        std::fs::remove_dir_all(d).unwrap();
    }

    fn put(p: PathBuf, b: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }

    #[test]
    fn mods_are_found_however_they_are_laid_out() {
        let d = folder("layout");
        put(d.join("Plain/My Mod.esp"), &plugin(0, &["FalloutNV.esm"]));
        put(d.join("Deep/Best Mod 1.2/Data/Textures/a.dds"), b"x");
        put(d.join("Two versions/A/x.esp"), b"x");
        put(d.join("Two versions/B/x.esp"), b"x");
        put(d.join("Hook/nvse/plugins/hook.dll"), b"x");
        let un = d.join("un");
        let m = take(&d.join("Plain"), &un, &[]).unwrap();
        assert_eq!((m.root, m.plugins, m.notes.len()), (d.join("Plain"), vec!["My Mod.esp".to_string()], 0));
        assert_eq!(take(&d.join("Deep"), &un, &[]).unwrap().root, d.join("Deep/Best Mod 1.2/Data"));
        assert!(take(&d.join("Two versions"), &un, &[]).unwrap_err().contains("several versions"));
        assert!(take(&d.join("Hook"), &un, &[]).unwrap().notes[0].contains(".dll"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_plugin_on_its_own_brings_its_archives_and_nothing_else() {
        let d = folder("alone");
        put(d.join("Gun.esp"), &plugin(0, &[]));
        for f in ["Gun - Textures.bsa", "Gun.bsa", "Gunner.bsa", "Other.esp"] {
            put(d.join(f), b"x");
        }
        let m = take(&d.join("Gun.esp"), &d.join("un"), &[]).unwrap();
        assert_eq!(all_files(&m.root), ["gun - textures.bsa", "gun.bsa", "gun.esp"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_zip_is_unpacked_once() {
        let d = folder("zip");
        put(d.join("src/textures/a.dds"), b"abc");
        // Windows' tar writes a zip by its ending (-a).
        let tar = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32/tar.exe")).filter(|p| p.is_file());
        let Some(tar) = tar else { return };
        assert!(Command::new(tar).args(["-a", "-cf"]).arg(d.join("Nice Mod.zip")).arg("-C").arg(d.join("src")).arg("textures").status().unwrap().success());
        let m = take(&d.join("Nice Mod.zip"), &d.join("un"), &[]).unwrap();
        assert_eq!((m.name.as_str(), std::fs::read(m.root.join("textures/a.dds")).unwrap()), ("Nice Mod", b"abc".to_vec()));
        std::fs::remove_file(m.root.join("textures/a.dds")).unwrap();
        put(m.root.join("textures/mark"), b"");
        assert_eq!(take(&d.join("Nice Mod.zip"), &d.join("un"), &[]).unwrap().root, m.root);
        assert!(m.root.join("textures/mark").is_file());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_translation_in_an_archive_with_a_russian_name_is_unpacked() {
        let d = folder("cyrillic");
        let files: [(&[u8], &[u8]); 2] = [("Прочти меня.txt".as_bytes(), b"x"), (b"Data/Rus.esp", &plugin(0, &["FalloutNV.esm"]))];
        put(d.join("Русский перевод.zip"), &crate::unzip::tests::stored(&files));
        let m = take(&d.join("Русский перевод.zip"), &d.join("un"), &[]).unwrap();
        assert_eq!((m.name.as_str(), m.plugins), ("Русский перевод", vec!["Rus.esp".to_string()]));
        // Windows' tar, for what is not read here, under the same name.
        put(d.join("Перевод.7z"), &std::fs::read(d.join("Русский перевод.zip")).unwrap());
        assert_eq!(take(&d.join("Перевод.7z"), &d.join("un"), &[]).unwrap().plugins, ["Rus.esp"]);
        assert_eq!(entries(&d.join("un")).iter().filter(|p| name_of(p).starts_with("opening")).count(), 0);
        assert!(!only_names("") && !only_names("tar: Truncated input file") && only_names("tar.exe: Archive entry has empty or unreadable filename ... skipping\ntar.exe: Error exit delayed from previous errors"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn why_a_mod_was_left_out_is_kept_until_its_file_changes() {
        let d = folder("words");
        put(d.join("A.zip"), b"x");
        put(d.join("B.zip"), b"x");
        let word = |from: &str, left: bool| Word { from: from.into(), left, text: "it needs\tC.esm.".into() };
        keep_words(&d, &["A.zip".into(), "B.zip".into()], &[word("A.zip", true), word("B.zip", false)]);
        let said = words(&d);
        assert_eq!((said.len(), said[0].left, said[0].text.as_str(), said[1].left), (2, true, "it needs C.esm.", false));
        // A run without B: its word stays, and A's goes when nothing is said of it.
        keep_words(&d, &["A.zip".into()], &[]);
        assert_eq!(words(&d).iter().map(|w| w.from.as_str()).collect::<Vec<_>>(), ["B.zip"]);
        // Another file of that name (its choices count as it).
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        put(choices_file(&d.join("B.zip")), b"[x] One");
        std::fs::File::options().write(true).open(d.join("B.choices.txt")).unwrap().set_modified(later).unwrap();
        assert!(words(&d).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn mods_stand_together_only_in_the_order_they_have_now() {
        let d = folder("together");
        put(d.join("ours/All together").join(nvv_cooked::files::LAYER_FILE), b"");
        let names = ["A".to_string(), "B".to_string()];
        assert!(all_together(&d.join("ours"), &names[..1], Some("1")) && !all_together(&d.join("ours"), &names, Some("1")));
        std::fs::remove_dir_all(d).unwrap();
        let m = Mod { notes: vec!["it brings a .dll".into(), "its installer offers choices; taken: Green. Change them in C:\\a.txt".into()], ..Default::default() };
        assert_eq!(m.for_the_window(), "it brings a .dll; its installer offers choices; taken: Green. Press Mod options to change that, then cook again.");
        assert_eq!([shown_name("Guns v1_1-39651-1-1.7z"), shown_name("Fallout 3"), shown_name("My Mod.esp")], ["Guns", "Fallout 3", "My Mod"]);
    }

    #[test]
    fn a_download_is_called_what_people_call_it() {
        let of = [
            ("Weapon Mods Expanded v1_1_4-39651-1-1-4", "Weapon Mods Expanded"),
            ("Weapon Mods Expanded", "Weapon Mods Expanded"),
            ("Fallout 3", "Fallout 3"),
            ("NMCs_Textures-43135-1-0-1569000000", "NMCs_Textures"),
            ("Semi-Auto Rifle 2.0", "Semi-Auto Rifle"),
            ("Русский перевод", "Русский перевод"),
            ("...", "Mod"),
        ];
        for (from, to) in of {
            assert_eq!(plain_name(from), to);
        }
        let mut m: Vec<Mod> = ["A", "a", "All together"].map(|n| Mod { name: n.into(), ..Default::default() }).into();
        name_apart(&mut m);
        assert_eq!(m.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["A", "a 2", "All together 2"]);
    }

    #[test]
    fn each_mod_is_cooked_alone_with_what_it_needs_and_all_together() {
        let d = folder("alone-sets");
        put(d.join("Lib/Lib.esm"), &plugin(1, &["FalloutNV.esm"]));
        put(d.join("Gun/Gun.esp"), &plugin(0, &["FalloutNV.esm", "Lib.esm"]));
        put(d.join("Lost/Lost.esp"), &plugin(0, &["Nowhere.esm"]));
        put(d.join("Broken/Broken.esp"), b"what");
        put(d.join("Look/textures/a.dds"), b"x");
        let own = ["FalloutNV.esm"];
        let mods: Vec<Mod> = ["Look", "Gun", "Lib", "Lost", "Broken"].iter().map(|n| take(&d.join(n), &d.join("un"), &own).unwrap()).collect();
        let (sets, out) = alone(&mods, &d, &own);
        let seen: Vec<(&str, Vec<&str>, Vec<&str>)> = sets.iter().map(|s| (s.id.as_str(), s.mods.iter().map(|m| m.name.as_str()).collect(), s.order.iter().map(String::as_str).collect())).collect();
        assert_eq!(seen, [("Look", vec!["Look"], vec![]), ("Gun", vec!["Gun", "Lib"], vec!["Lib.esm", "Gun.esp"]), ("Lib", vec!["Lib"], vec!["Lib.esm"])]);
        assert_eq!(out.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["Lost", "Broken"]);
        assert!(out[0].1.contains("Nowhere.esm"));
        let all = together(mods[..3].to_vec(), &[], &d, &own).unwrap();
        assert_eq!((all.id.as_str(), all.title.as_str(), all.order.len()), (TOGETHER, "All 3 mods together", 2));
        assert_eq!(together(mods[..2].to_vec(), &[], &d, &own).unwrap().title, "Look + Gun");
        assert!(together(mods[..1].to_vec(), &[], &d, &own).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn plugins_load_by_flag_and_after_what_they_need() {
        let d = folder("order");
        put(d.join("a.esp"), &plugin(0, &["FalloutNV.esm", "Lib.esp"]));
        put(d.join("Lib.esp"), &plugin(1, &["falloutnv.ESM"]));
        put(d.join("b.esp"), &plugin(0, &["Missing.esm"]));
        let list: Vec<(String, Header)> = ["a.esp", "b.esp", "Lib.esp", "LIB.esp"].iter().map(|n| (n.to_string(), header(&d.join(if *n == "LIB.esp" { "Lib.esp" } else { n })).unwrap())).collect();
        let (order, lacking) = load_order(&["FalloutNV.esm"], &list);
        assert_eq!(order, ["Lib.esp", "a.esp"]);
        assert_eq!(lacking, [("b.esp".to_string(), "Missing.esm".to_string())]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_order_file_orders_switches_off_and_takes_in_new_mods() {
        let d = folder("orderfile");
        for m in ["B mod/textures/a.dds", "A mod/textures/a.dds", "-odd/textures/a.dds"] {
            put(d.join(m), b"x");
        }
        put(d.join("readme.txt"), b"x");
        let names = |v: Vec<PathBuf>| v.iter().map(|p| name_of(p)).collect::<Vec<_>>();
        assert_eq!(names(ordered(&d)), ["-odd", "A mod", "B mod"]);
        std::fs::write(d.join("order.txt"), "B mod\n- a mod\ngone\n").unwrap();
        assert_eq!(names(ordered(&d)), ["B mod", "-odd"]);
        let kept = std::fs::read_to_string(d.join("order.txt")).unwrap();
        assert!(kept.ends_with("B mod\r\n- A mod\r\n-odd\r\n"), "{kept}");
        assert_eq!(names(ordered(&d)), ["B mod", "-odd"]);
        assert_eq!(listed(&d), [(true, "B mod".to_string()), (false, "A mod".to_string()), (true, "-odd".to_string())]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
