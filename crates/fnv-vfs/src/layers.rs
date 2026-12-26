//! Mod folders laid over the game's Data folder for a program run on its own (New Vitas's cook tools): the
//! caller names them once in [`ENV`], and each tool asks here where a file is. Nothing is copied or linked and
//! the game's folder stays as it is.
//!
//! The rule is [`Vfs::open_for_plugins_layered`]'s: a later folder beats an earlier one and all beat Data; loose
//! files beat archives; an archive in Data is read when a loaded plugin owns it, one in a mod folder always.

use crate::Vfs;
use std::path::{Path, PathBuf};

/// The mod folders, lowest first, with `|` between them (no Windows file name holds one).
pub const ENV: &str = "NVV_MOD_LAYERS";

/// The folders `text` ([`ENV`]'s value) names.
pub fn parse(text: &str) -> Vec<PathBuf> {
    text.split('|').map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
}

/// This run's mod folders, lowest first; none for the plain game.
pub fn roots() -> Vec<PathBuf> {
    std::env::var(ENV).map(|t| parse(&t)).unwrap_or_default()
}

/// Where the Data folder's file `rel` is: in the highest of `roots` that has it, else in `data` (there or not).
pub fn file_in(data: &Path, roots: &[PathBuf], rel: impl AsRef<Path>) -> PathBuf {
    let rel = rel.as_ref();
    roots.iter().rev().map(|r| r.join(rel)).find(|p| p.is_file()).unwrap_or_else(|| data.join(rel))
}

/// [`file_in`] with this run's folders: a plugin, `Music\...`, `Credits.txt`.
pub fn file(data: &Path, rel: impl AsRef<Path>) -> PathBuf {
    file_in(data, &roots(), rel)
}

/// Set to 1 when the Data folder's own loose files count (a translated copy keeps its fonts there). Otherwise
/// they are left out, so that a copy with other mods' files lying in Data still gives the plain game.
pub const LOOSE_ENV: &str = "NVV_LOOSE_DATA";

/// The game's files as this run sees them: Data's archives, its loose files where [`LOOSE_ENV`] says so, and the
/// mod folders' archives and loose files.
pub fn open<S: AsRef<str>>(data: &Path, plugins: &[S]) -> Vfs {
    open_in(data, &roots(), plugins, std::env::var(LOOSE_ENV).is_ok_and(|v| v == "1"))
}

pub fn open_in<S: AsRef<str>>(data: &Path, roots: &[PathBuf], plugins: &[S], loose_data: bool) -> Vfs {
    let mut files = Vfs::order_for_plugins_layered(data, roots, plugins).0;
    // A mod folder's archive that no plugin owns (a texture pack's; the player's launcher lists it in the ini):
    // under the plugins' archives, over the game's own.
    let game = crate::archive_list();
    let at = files.iter().rposition(|f| game.iter().any(|g| g.eq_ignore_ascii_case(&f.0))).map_or(0, |i| i + 1);
    let mut alone: Vec<(String, PathBuf)> = Vec::new();
    for p in roots.iter().flat_map(std::fs::read_dir).flatten().flatten().map(|e| e.path()) {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".bsa") && !files.iter().chain(&alone).any(|f| f.0.eq_ignore_ascii_case(&name)) {
            alone.push((name, p));
        }
    }
    files.splice(at..at, alone);
    let mut vfs = Vfs::open_archives(data, &files);
    if loose_data {
        vfs.index_loose(data);
    }
    for r in roots {
        vfs.index_loose(r);
    }
    vfs
}

/// What `plugins`, mods put into the game's own Data folder, bring there: their archives' files and all loose ones.
pub fn installed<S: AsRef<str>>(data: &Path, plugins: &[S]) -> Vfs {
    let stems: Vec<String> = plugins.iter().filter_map(|p| Some(p.as_ref().rsplit_once('.')?.0.to_ascii_lowercase())).collect();
    let mut files = Vfs::order_for_plugins_layered(data, &[], plugins).0;
    files.retain(|(name, _)| stems.iter().any(|s| name.to_ascii_lowercase().starts_with(s.as_str())));
    let mut vfs = Vfs::open_archives(data, &files);
    vfs.index_loose(data);
    vfs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_folder_with_the_file_wins_and_data_is_the_last_resort() {
        let top = std::env::temp_dir().join(format!("nvf-layers-{}", std::process::id()));
        let [data, low, high] = ["data", "low mod", "high"].map(|n| top.join(n));
        for d in [&data, &low, &high] {
            std::fs::create_dir_all(d.join("Music")).unwrap();
        }
        for (d, f) in [(&data, "a.esm"), (&low, "a.esm"), (&low, "b.esp"), (&high, "b.esp"), (&high, "Music/x.mp3")] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let roots = parse(&format!("{} | {}|", low.display(), high.display()));
        assert_eq!(roots, [low.clone(), high.clone()]);
        assert_eq!(file_in(&data, &roots, "a.esm"), low.join("a.esm"));
        assert_eq!(file_in(&data, &roots, "b.esp"), high.join("b.esp"));
        assert_eq!(file_in(&data, &roots, "Music/x.mp3"), high.join("Music/x.mp3"));
        assert_eq!(file_in(&data, &roots, "none.esp"), data.join("none.esp"));
        assert_eq!(file_in(&data, &[], "a.esm"), data.join("a.esm"));
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn datas_own_loose_files_count_only_when_asked_and_a_mods_always() {
        let top = std::env::temp_dir().join(format!("nvf-layers-loose-{}", std::process::id()));
        let [data, modded] = ["data", "mod"].map(|n| top.join(n));
        for (d, f, t) in [(&data, "a", "data"), (&data, "b", "data"), (&modded, "b", "mod")] {
            std::fs::create_dir_all(d.join("textures")).unwrap();
            std::fs::write(d.join("textures").join(f), t).unwrap();
        }
        let read = |v: &Vfs, p: &str| v.read(p).map(|b| String::from_utf8(b.unwrap()).unwrap());
        let plain = open_in(&data, &[], &["FalloutNV.esm"], false);
        assert_eq!(read(&plain, "textures\\a"), None);
        let all = open_in(&data, &[modded.clone()], &["FalloutNV.esm"], true);
        assert_eq!((read(&all, "Textures/a"), read(&all, "textures\\b")), (Some("data".into()), Some("mod".into())));
        let mods = open_in(&data, &[modded], &["FalloutNV.esm"], false);
        assert_eq!((read(&mods, "textures\\a"), read(&mods, "textures\\b")), (None, Some("mod".into())));
        std::fs::remove_dir_all(top).unwrap();
    }
}
