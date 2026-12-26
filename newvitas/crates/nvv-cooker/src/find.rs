// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! Where the player's copy of the game is, and what Windows says of its drives.

use std::path::{Path, PathBuf};

/// The Data folder of a game folder (or the Data folder itself), or of the English copy (else the first) where
/// the shop put one a language side by side in it.
pub fn data_dir(p: &Path) -> Option<PathBuf> {
    let own = [p.to_path_buf(), p.join("Data")].into_iter().find(|d| d.join("FalloutNV.esm").is_file());
    own.or_else(|| {
        let all = languages(p);
        all.iter().find(|d| d.to_string_lossy().to_ascii_lowercase().contains("english")).or(all.first()).cloned()
    })
}

/// A whole game under `p`, not a mod that brings a FalloutNV.esm of its own.
pub fn is_game(p: &Path) -> bool {
    p.is_dir() && data_dir(p).is_some_and(|d| whole(&d))
}

fn whole(data: &Path) -> bool {
    data.join("FalloutNV.esm").is_file() && data.join("Fallout - Meshes.bsa").is_file()
}

fn folders(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.is_dir()).collect();
    v.sort();
    v
}

/// The Data folders of the copies directly under `p` (`Fallout New Vegas English\\Data`, `... German\\Data`).
fn languages(p: &Path) -> Vec<PathBuf> {
    folders(p).into_iter().flat_map(|d| [d.join("Data"), d]).filter(|d| whole(d)).collect()
}

/// The copies beside the one at `data`, each a game of its own in another language.
pub fn other_languages(data: &Path) -> Vec<PathBuf> {
    let named = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(NAME));
    let Some(game) = data.parent().filter(|g| named(g)) else { return Vec::new() };
    game.parent().map(languages).unwrap_or_default().into_iter().filter(|d| d != data && d.parent().is_some_and(named)).collect()
}

/// How the game's folder begins, whatever the edition ("Fallout New Vegas enplczru" is Steam's for Poland, the
/// Czech Republic and Russia).
const NAME: &str = "fallout new vegas";

/// The game where Steam, GOG or the Epic Games Store put it: the install's registry keys,
/// else Steam's libraries, else the Epic Games launcher's installs.
pub fn game() -> Option<PathBuf> {
    find_game_registry_or_steam().or_else(find_game_epic)
}

/// The Epic Games Store's copy: each game the launcher installed has a manifest
/// (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`, JSON) naming its
/// `InstallLocation`; the one with FalloutNV.esm is the game. Else its usual folders.
fn find_game_epic() -> Option<PathBuf> {
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let manifests = program_data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
    if let Ok(dir) = std::fs::read_dir(&manifests) {
        for e in dir.flatten() {
            let p = e.path();
            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("item")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            if let Some(d) = json_string(&text, "InstallLocation").and_then(|loc| data_dir(Path::new(&loc))) {
                return Some(d);
            }
        }
    }
    let drives = ["C", "D", "E", "F"];
    for drive in drives {
        for sub in [r"Program Files\Epic Games", "Epic Games"] {
            for name in ["FalloutNewVegas", "Fallout New Vegas", "FalloutNV"] {
                if let Some(d) = data_dir(&PathBuf::from(format!(r"{drive}:\{sub}\{name}"))) {
                    return Some(d);
                }
            }
        }
    }
    None
}

/// The string value of `key` in a JSON text (its first occurrence), its escapes undone:
/// enough for the launcher's manifests without a JSON reader.
fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// The game where Steam or GOG put it: the install's registry keys, else Steam's libraries.
fn find_game_registry_or_steam() -> Option<PathBuf> {
    let keys = [
        (r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\FalloutNV", "Installed Path"),
        (r"HKLM\SOFTWARE\Bethesda Softworks\FalloutNV", "Installed Path"),
        (r"HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\1454587428", "path"),
        (r"HKLM\SOFTWARE\GOG.com\Games\1454587428", "path"),
    ];
    for (key, value) in keys {
        if let Some(d) = reg_value(key, value).and_then(|p| data_dir(Path::new(&p))) {
            return Some(d);
        }
    }
    for steam in steam_dirs() {
        let vdf = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
        let mut libraries = vec![steam.clone()];
        for l in vdf.lines() {
            let l = l.trim();
            if let Some(rest) = l.strip_prefix("\"path\"") {
                let p = rest.trim().trim_matches('"').replace("\\\\", "\\");
                libraries.push(PathBuf::from(p));
            }
        }
        for lib in libraries {
            // The usual name first (it is the shortest, so the first of the sorted).
            let editions = folders(&lib.join("steamapps").join("common"));
            let mut editions = editions.iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(NAME)));
            if let Some(d) = editions.find_map(|p| data_dir(p)) {
                return Some(d);
            }
        }
    }
    None
}

/// Where Steam is installed (from the registry, else its usual folder).
pub fn steam_dirs() -> Vec<PathBuf> {
    let mut steams: Vec<PathBuf> = Vec::new();
    for (key, value) in [(r"HKCU\Software\Valve\Steam", "SteamPath"), (r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath")] {
        if let Some(p) = reg_value(key, value) {
            steams.push(PathBuf::from(p));
        }
    }
    steams.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
    steams.retain(|p| p.is_dir());
    steams.dedup();
    steams
}

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain([0]).collect()
}

/// A registry text, asked of Windows itself: `reg query` writes in the console's code page, in which a path
/// with other letters (a Russian folder name) was lost.
#[cfg(windows)]
fn reg_value(key: &str, value: &str) -> Option<String> {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(root: isize, key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut u16, size: *mut u32) -> i32;
    }
    let (root, key) = key.split_once('\\')?;
    // HKEY_LOCAL_MACHINE and HKEY_CURRENT_USER, as winreg.h extends them to a pointer's size.
    let root = match root {
        "HKLM" => 0x8000_0002_u32 as i32 as isize,
        "HKCU" => 0x8000_0001_u32 as i32 as isize,
        _ => return None,
    };
    let (key, value) = (wide(key.as_ref()), wide(value.as_ref()));
    let mut text = vec![0u16; 4096];
    let mut size = (text.len() * 2) as u32;
    // SAFETY: both names end in a zero, `size` is the room of `text` in bytes; 2 (RRF_RT_REG_SZ) takes texts
    // alone and expands %names%.
    let failed = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), 2, std::ptr::null_mut(), text.as_mut_ptr(), &mut size) };
    if failed != 0 {
        return None;
    }
    let text = &text[..(size as usize / 2).min(text.len())];
    Some(String::from_utf16_lossy(text).trim_end_matches('\0').trim().to_string()).filter(|t| !t.is_empty())
}

#[cfg(not(windows))]
fn reg_value(_: &str, _: &str) -> Option<String> {
    None
}

/// Free room for the player on the drive holding the folder `p` (`fsutil`, asked before, wants an administrator).
#[cfg(windows)]
pub fn free_bytes(p: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(folder: *const u16, mine: *mut u64, whole: *mut u64, free: *mut u64) -> i32;
    }
    let p = wide(p.as_os_str());
    let mut mine = 0u64;
    // SAFETY: the path ends in a zero; the numbers not wanted may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(p.as_ptr(), &mut mine, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(mine)
}

#[cfg(not(windows))]
pub fn free_bytes(_: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn windows_answers() {
        assert!(free_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
        assert!(free_bytes(Path::new("no such folder")).is_none());
        assert!(reg_value(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "ProductName").is_some_and(|n| n.contains("Windows")));
        assert!(reg_value(r"HKLM\SOFTWARE\Microsoft", "no such value").is_none());
    }

    #[test]
    fn a_copy_a_language_and_a_mod_with_the_games_plugin() {
        let top = std::env::temp_dir().join(format!("nvv-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let put = |d: &str, files: &[&str]| {
            let d = top.join(d);
            std::fs::create_dir_all(&d).unwrap();
            files.iter().for_each(|f| std::fs::write(d.join(f), "").unwrap());
        };
        let game = ["FalloutNV.esm", "Fallout - Meshes.bsa"];
        put("Epic/Fallout New Vegas English/Data", &game);
        put("Epic/Fallout New Vegas German/Data", &game);
        put("Игры/Fallout New Vegas enplczru/Data", &game);
        put("Перевод/Data", &["FalloutNV.esm"]);
        let english = top.join("Epic/Fallout New Vegas English/Data");
        assert_eq!(data_dir(&top.join("Epic")), Some(english.clone()));
        assert_eq!(other_languages(&english), [top.join("Epic").join("Fallout New Vegas German").join("Data")]);
        let german = top.join("Epic/Fallout New Vegas German");
        assert_eq!(data_dir(&german), Some(german.join("Data")));
        assert!(is_game(&top.join("Игры/Fallout New Vegas enplczru")) && !is_game(&top.join("Перевод")));
        assert!(other_languages(&top.join("Игры/Fallout New Vegas enplczru/Data")).is_empty());
        std::fs::remove_dir_all(top).unwrap();
    }

    /// An Epic Games manifest's install folder, its backslashes escaped as JSON writes them.
    #[test]
    fn reads_an_epic_manifests_install_folder() {
        let text = r#"{ "FormatVersion": 0, "DisplayName": "Fallout: New Vegas", "InstallLocation" : "D:\\Epic Games\\FalloutNewVegas", "x": "\u00e9" }"#;
        assert_eq!(json_string(text, "InstallLocation").as_deref(), Some(r"D:\Epic Games\FalloutNewVegas"));
        assert_eq!(json_string(text, "x").as_deref(), Some("\u{e9}"));
        assert_eq!(json_string(text, "Missing"), None);
    }
}
