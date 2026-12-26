// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! Where the player's copy of the game is, and what Windows says of its drives.

use std::path::{Path, PathBuf};

/// The archives of the game alone: a mod has none of these names.
pub const ARCHIVES: [&str; 6] = ["Fallout - Meshes.bsa", "Fallout - Textures.bsa", "Fallout - Textures2.bsa", "Fallout - Misc.bsa", "Fallout - Sound.bsa", "Fallout - Voices1.bsa"];

/// How deep a game is looked for under the folder named, and in how many folders at most.
const DEEP: usize = 6;
const MOST: usize = 5_000;

/// The Data folder of the whole game at `p`: a game's folder, its Data folder, a file or a folder in it, or any
/// folder it lies somewhere under. Of several the English one (a shop may put one a language side by side), else
/// the one least deep.
pub fn data_dir(p: &Path) -> Option<PathBuf> {
    near(p, whole).or_else(|| around(p, whole))
}

/// The same of a game that is not whole (the rest was not downloaded, or not unpacked).
pub fn some_of_it(p: &Path) -> Option<PathBuf> {
    let some = |d: &Path| d.join("FalloutNV.esm").is_file() || ARCHIVES.iter().any(|a| d.join(a).is_file());
    near(p, some).or_else(|| around(p, some))
}

/// The game one of whose own folders was named (`Data/Music`).
fn around(p: &Path, good: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    p.ancestors().skip(1).take(4).flat_map(|a| [a.to_path_buf(), a.join("Data")]).find(|d| good(d))
}

fn near(p: &Path, good: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let p = if p.is_file() { p.parent()? } else { p };
    if let Some(d) = [p.to_path_buf(), p.join("Data")].into_iter().find(|d| good(d)) {
        return Some(d);
    }
    let all = under(p, DEEP, &good);
    let english = |d: &&PathBuf| d.strip_prefix(p).is_ok_and(|r| r.to_string_lossy().to_ascii_lowercase().contains("english"));
    all.iter().find(english).or(all.first()).cloned()
}

/// The folders under `p` that are `good`, the least deep first; what is in one of them is not looked at.
fn under(p: &Path, deep: usize, good: &impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let (mut found, mut now, mut seen) = (Vec::new(), vec![p.to_path_buf()], 0);
    for _ in 0..deep {
        let mut next = Vec::new();
        for d in now.iter().flat_map(|d| folders(d)) {
            seen += 1;
            if seen > MOST {
                return found;
            }
            if good(&d) { found.push(d) } else { next.push(d) }
        }
        now = next;
    }
    found
}

/// The game, or a part of it, and not a mod: one that brings a FalloutNV.esm of its own has none of [`ARCHIVES`].
pub fn is_game(p: &Path) -> bool {
    if p.is_file() {
        return p.file_name().is_some_and(|n| ["FalloutNV.exe", "FalloutNVLauncher.exe", "FalloutNV.esm"].iter().any(|g| n.eq_ignore_ascii_case(g))) && data_dir(p).is_some() || zip_of_it(p);
    }
    // (Not what lies around it: a mod may be kept in the game's folder.)
    p.is_dir() && near(p, |d| ARCHIVES.iter().any(|a| d.join(a).is_file())).is_some()
}

/// Whether the .zip file `p` holds an archive of the game or its add-ons, by the list of names at its end.
pub fn zip_of_it(p: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    let len = f.metadata().map_or(0, |m| m.len());
    let mut end = Vec::new();
    if f.seek(SeekFrom::Start(len.saturating_sub(4 << 20))).is_err() || f.read_to_end(&mut end).is_err() {
        return false;
    }
    let add_ons = ["DeadMoney - Main.bsa", "HonestHearts - Main.bsa", "OldWorldBlues - Main.bsa", "LonesomeRoad - Main.bsa"];
    ARCHIVES.iter().chain(&add_ons).any(|a| end.windows(a.len()).any(|w| w.eq_ignore_ascii_case(a.as_bytes())))
}

/// Whether the game in `data` has the files of an archive lying loose in `folder` (its archives were taken apart).
pub fn taken_apart(data: &Path, folder: &str) -> bool {
    data.parent().is_some_and(|g| g.join("FalloutNV.exe").is_file()) && std::fs::read_dir(data.join(folder)).is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.path().is_dir())))
}

fn whole(data: &Path) -> bool {
    let has = |a: &str, loose: &str| data.join(a).is_file() || taken_apart(data, loose);
    data.join("FalloutNV.esm").is_file() && has(ARCHIVES[0], "meshes") && has(ARCHIVES[1], "textures")
}

fn folders(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.is_dir()).collect();
    v.sort();
    v
}

/// The Data folders of the copies directly under `p` (`Fallout New Vegas English\\Data`, `... German\\Data`).
fn languages(p: &Path) -> Vec<PathBuf> {
    under(p, 2, &whole)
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
/// else Steam's libraries, else the Epic Games launcher's installs; else a copy lying where games are put.
pub fn game() -> Option<PathBuf> {
    find_game_registry_or_steam().or_else(find_game_epic).or_else(|| lying_about(&places()))
}

/// Where a copy that no shop tells of may lie: on every drive the folders for games, and one of the game's name; the
/// player's own folders.
fn places() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for drive in drives() {
        for f in ["XboxGames", "GOG Games", "Epic Games", "Games", "Игры", "SteamLibrary", "Program Files", "Program Files (x86)", "ModifiableWindowsApps"] {
            out.push(drive.join(f));
        }
        out.extend(folders(&drive).into_iter().filter(|d| named_so(d)));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        out.extend(["Downloads", "Desktop", "Documents", "Games"].map(|f| home.join(f)));
    }
    out
}

/// A whole game in one of `places`: under a folder that is named like it, so that not all of a PC is gone through.
fn lying_about(places: &[PathBuf]) -> Option<PathBuf> {
    places.iter().find_map(|p| {
        if named_so(p) {
            return data_dir(p);
        }
        let first = folders(p);
        first.iter().filter(|d| named_so(d)).find_map(|d| data_dir(d))
            .or_else(|| first.iter().flat_map(|d| folders(d)).filter(|d| named_so(d)).find_map(|d| data_dir(&d)))
    })
}

/// Whether a folder's name speaks of the game, however it is written.
fn named_so(p: &Path) -> bool {
    let n: String = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).collect();
    ["newvegas", "falloutnv", "fnv", "нювегас"].iter().any(|w| n.contains(w))
}

/// The PC's own drives (not those of a network, which may keep one waiting, nor CDs).
#[cfg(windows)]
fn drives() -> Vec<PathBuf> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    (b'C'..=b'Z')
        .map(|l| PathBuf::from(format!("{}:\\", l as char)))
        // SAFETY: the path ends in a zero. 2 and 3: removable and fixed.
        .filter(|d| matches!(unsafe { GetDriveTypeW(wide(d.as_os_str()).as_ptr()) }, 2 | 3))
        .collect()
}

#[cfg(not(windows))]
fn drives() -> Vec<PathBuf> {
    Vec::new()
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
            // (The other games' folders are not gone through.)
            let Some(text) = std::fs::read_to_string(&p).ok().filter(|t| t.contains("Vegas")) else { continue };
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
        let game = ["FalloutNV.esm", "Fallout - Meshes.bsa", "Fallout - Textures.bsa"];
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

        // Wherever it lies, however deep, and whatever its folder is called.
        put("Загрузки/fallout nv (1)/New folder/game/Data", &game);
        put("Загрузки/fallout nv (1)/New folder/game/Data/Music/BTTL", &["a.mp3"]);
        put("Загрузки/fallout nv (1)/New folder/game", &["FalloutNV.exe"]);
        put("Загрузки/fallout nv (1)/New folder/game/mods/A mod", &["a.esp"]);
        let odd = top.join("Загрузки/fallout nv (1)/New folder/game");
        for p in [top.join("Загрузки"), top.join("Загрузки/fallout nv (1)"), odd.clone(), odd.join("Data"), odd.join("FalloutNV.exe"), odd.join("Data/Music/BTTL"), odd.join("Data/FalloutNV.esm")] {
            assert_eq!(data_dir(&p).map(|d| d.canonicalize().unwrap()), Some(odd.join("Data").canonicalize().unwrap()), "{}", p.display());
        }
        assert!(is_game(&odd.join("FalloutNV.exe")) && is_game(&top.join("Загрузки")));
        assert!(!is_game(&odd.join("mods/A mod")) && !is_game(&odd.join("mods/A mod/a.esp")));
        assert_eq!(lying_about(&[top.join("nothing"), top.join("Загрузки")]), Some(odd.join("Data")));
        // Taken apart, and a part of one.
        put("Apart", &["FalloutNV.exe"]);
        put("Apart/Data", &["FalloutNV.esm"]);
        assert!(data_dir(&top.join("Apart")).is_none() && some_of_it(&top.join("Apart")).is_some());
        put("Apart/Data/meshes/actors", &[]);
        put("Apart/Data/textures/actors", &[]);
        assert!(data_dir(&top.join("Apart")).is_some());
        put("Part/x/Data", &["Fallout - Sound.bsa"]);
        assert!(data_dir(&top.join("Part")).is_none() && is_game(&top.join("Part")));
        assert_eq!(some_of_it(&top.join("Part")), Some(top.join("Part/x/Data")));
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
