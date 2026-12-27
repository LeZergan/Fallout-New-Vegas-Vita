// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! A cook of mods over the plain game's: what the mods leave as it was is not made again.
//!
//! `nvv-cooker` sets `NVV_COOK_BASE` (the plain game's cooked folder) and `NVV_MOD_PLUGINS`
//! (the mods' plugins, joined by `|`) beside `fnv_vfs::layers::ENV` (the mods' folders). A
//! cooked file's name is a hash of what it was made from, so one the plain game's cook has is
//! the same as long as no mod has one of the files it was read from (this module) and no
//! mod's plugin changes the records behind it (its caller). What is made all the same but
//! comes out the same is left out by the cooker at the end, so a skip only saves time.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const BASE_ENV: &str = "NVV_COOK_BASE";
/// The game's Data folder, when mods installed there are cooked.
pub const DATA_ENV: &str = "NVV_MOD_DATA";
pub const PLUGINS_ENV: &str = "NVV_MOD_PLUGINS";

pub struct Over {
    pub base: PathBuf,
    /// The mods' files, lower case with `\`.
    files: HashSet<String>,
    /// Cooked names of the pictures they change.
    pictures: HashSet<String>,
    plugins: Vec<String>,
    /// The pictures that shaped the geometry they are on (None: an older cook, that does not say).
    cutouts: Option<HashSet<String>>,
}

/// What a texture's file stands for in cooked data: itself, and for a normal map, a mask or a
/// glow map the picture it belongs to.
fn pictures_of(path: &str) -> Vec<String> {
    let Some(stem) = path.strip_suffix(".dds").filter(|p| p.starts_with("textures\\")) else { return Vec::new() };
    let owner = stem.rsplit_once('_').filter(|(_, end)| matches!(*end, "n" | "m" | "g" | "em" | "e" | "s" | "sk" | "hl" | "msn"));
    std::iter::once(path.to_string()).chain(owner.map(|(p, _)| format!("{p}.dds"))).collect()
}

impl Over {
    fn new(base: PathBuf, files: impl IntoIterator<Item = String>, plugins: Vec<String>) -> Over {
        let files: HashSet<String> = files.into_iter().map(|f| f.to_ascii_lowercase().replace('/', "\\")).collect();
        let pictures = files.iter().flat_map(|f| pictures_of(f)).map(|p| crate::hash_name(&p)).collect();
        let cutouts = nvv_cooked::files::read_to_string(base.join(nvv_cooked::lists::CUTOUTS)).ok().map(|t| t.lines().filter_map(|l| Some(format!("{}.dds", l.split(' ').next()?))).collect());
        Over { base, files, pictures, cutouts, plugins: plugins.into_iter().map(|p| p.to_ascii_lowercase()).collect() }
    }

    /// Whether a mod has the file.
    pub fn touches(&self, path: &str) -> bool {
        self.files.contains(&path.to_ascii_lowercase())
    }

    /// Whether a mod has a file in one of `folders` (each with its last `\`).
    pub fn touches_in(&self, folders: &[&str]) -> bool {
        self.files.iter().any(|f| folders.iter().any(|d| f.starts_with(d)))
    }

    /// Whether a mod has a skeleton (whatever is bound to one is made again).
    pub fn touches_skeletons(&self) -> bool {
        self.files.iter().any(|f| f.ends_with(".nif") && f.contains("skeleton"))
    }

    /// Whether a mod changes a picture of these cooked names that shaped the geometry it is on. (Of the others
    /// only the picture is made again: [`crate::Cooker::cook_pictures`].)
    pub fn touches_shapes<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> bool {
        !self.pictures.is_empty() && names.into_iter().any(|n| self.pictures.contains(n) && self.cutouts.as_ref().is_none_or(|c| c.contains(n)))
    }

    /// The pictures mods change, by their paths in the game.
    pub fn pictures(&self) -> Vec<String> {
        let mut all: Vec<String> = self.files.iter().flat_map(|f| pictures_of(f)).collect();
        all.sort();
        all.dedup();
        all
    }

    pub fn is_mod(&self, plugin: &str) -> bool {
        self.plugins.contains(&plugin.to_ascii_lowercase())
    }
}

/// The mods this run cooks; None in a cook of the plain game (or with `NVV_COOK_ALL`, which
/// makes everything again, to check the skips).
pub fn over() -> Option<&'static Over> {
    static OVER: OnceLock<Option<Over>> = OnceLock::new();
    OVER.get_or_init(|| {
        let base = PathBuf::from(std::env::var_os(BASE_ENV)?);
        if std::env::var_os("NVV_COOK_ALL").is_some() {
            return None;
        }
        let roots = fnv_vfs::layers::roots();
        let plugins: Vec<String> = std::env::var(PLUGINS_ENV).unwrap_or_default().split('|').filter(|p| !p.is_empty()).map(str::to_string).collect();
        let mut files = match roots.split_first() {
            Some((first, rest)) => fnv_vfs::layers::open_in(first, rest, &plugins, true).paths(|_| true),
            None => Vec::new(),
        };
        // Mods put into the game's own folder: its loose files, and the archives of their plugins.
        if let Some(data) = std::env::var_os(DATA_ENV).map(PathBuf::from) {
            files.extend(fnv_vfs::layers::installed(&data, &plugins).paths(|_| true));
        }
        Some(Over::new(base, files, plugins))
    })
    .as_ref()
}

/// Whether the plain cook's own file stands for this one: cooking mods, and none of them has
/// one of `sources`.
pub fn as_before(sources: &[&str]) -> bool {
    over().is_some_and(|o| !sources.iter().any(|s| o.touches(s)))
}

/// Whether the plain game's cook has picture `name`.
pub fn has_picture(name: &str) -> bool {
    over().is_some_and(|o| nvv_cooked::texpak::pack(&o.base).is_some_and(|p| p.entry(name).is_some()))
}

/// Writes a file that others may be reading or writing just now: whole or not at all.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = path.with_extension(format!("{}-{n}.part", std::process::id()));
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, path).or_else(|e| {
        let _ = std::fs::remove_file(&part);
        // Another tool wrote the same file and it is being read.
        if path.is_file() { Ok(()) } else { Err(e) }
    })
}

/// Writes a list anew that tools beside this one may be reading: they see the old one or the new one, never half
/// of one. A reader holds it for a moment only; one that holds it longer is an error, not the old list kept.
pub fn write_anew(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&part, bytes)?;
    let mut tries = 0;
    loop {
        match std::fs::rename(&part, path) {
            Err(_) if tries < 200 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_written_anew_is_never_read_in_half() {
        let p = std::env::temp_dir().join(format!("nvv-anew-{}.txt", std::process::id()));
        write_anew(&p, &[b'a'; 50_000]).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| (0..40).for_each(|i| write_anew(&p, &[b'a' + i % 2; 50_000]).unwrap()));
            for _ in 0..200 {
                // (Windows may refuse the opening in the moment of the change; a half is what must not be.)
                if let Ok(b) = std::fs::read(&p) {
                    assert!(b.len() == 50_000 && b.iter().all(|x| *x == b[0]));
                }
            }
        });
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn a_mods_files_name_the_pictures_they_change() {
        let files = ["Textures/Armor/Coat_n.dds", "meshes\\weapons\\gun.nif", "sound/voice/a.ogg"].map(str::to_string);
        let o = Over::new(PathBuf::new(), files, vec!["Gun.esp".into()]);
        let name = |p: &str| crate::hash_name(p);
        assert!(o.touches("meshes\\weapons\\GUN.nif") && !o.touches("meshes\\weapons\\gun2.nif"));
        assert!(o.touches_shapes(&[name("textures\\armor\\coat.dds")]));
        assert!(!o.touches_shapes(&[name("textures\\armor\\hat.dds")]));
        assert!(o.touches_in(&["sound\\"]) && !o.touches_in(&["meshes\\landscape\\"]));
        assert!(o.is_mod("gun.ESP") && !o.is_mod("FalloutNV.esm"));
    }

    #[test]
    fn a_file_written_whole_replaces_the_one_there() {
        let p = std::env::temp_dir().join(format!("nvv-whole-{}", std::process::id())).join("a.dds");
        write_whole(&p, b"one").unwrap();
        write_whole(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
