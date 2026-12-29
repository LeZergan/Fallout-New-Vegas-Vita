// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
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
    near(p, some).or_else(|| around(p, some))
}

fn some(d: &Path) -> bool {
    d.join("FalloutNV.esm").is_file() || ARCHIVES.iter().any(|a| d.join(a).is_file())
}

/// Whether `d` holds a part of the game itself. (A translation brings a FalloutNV.esm too, and no more.)
fn part(d: &Path) -> bool {
    ARCHIVES.iter().any(|a| d.join(a).is_file()) || d.join("FalloutNV.esm").is_file() && d.parent().is_some_and(|g| g.join("FalloutNV.exe").is_file())
}

/// The Data folder of such a part that `good` says yes to: `p`'s as in [`data_dir`], or one under `p` alone.
pub fn part_of_it(p: &Path, about: bool, good: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let good = |d: &Path| part(d) && good(d);
    near(p, good).or_else(|| if about { around(p, good) } else { None })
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

/// What a player names, as a path: without the quotes and spaces around it, and a shortcut as what it leads to.
pub fn named(p: &Path) -> PathBuf {
    let plain = match p.to_str().map(|s| s.trim().trim_matches('"').trim()) {
        Some(s) if !s.is_empty() && !p.exists() => PathBuf::from(s),
        _ => p.to_path_buf(),
    };
    shortcut(&plain).unwrap_or(plain)
}

/// Where a shortcut to the game leads: a Windows one (.lnk) names a file of it, or the shop's program and the
/// game's folder; Steam's (.url) names its number (22380, and 22490 in Russia).
fn shortcut(p: &Path) -> Option<PathBuf> {
    let is = |e: &str| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
    if !(is("lnk") || is("url")) || !p.metadata().is_ok_and(|m| m.is_file() && m.len() < 1 << 20) {
        return None;
    }
    let bytes = std::fs::read(p).ok()?;
    if is("url") {
        let text = String::from_utf8_lossy(&bytes);
        return ["rungameid/22380", "rungameid/22490"].iter().any(|g| text.contains(g)).then(game).flatten();
    }
    // The paths in it are texts of two bytes a letter, at an even or an odd place, and of one.
    let wide = |from: usize| String::from_utf16_lossy(&bytes.get(from..).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
    [wide(0), wide(1), String::from_utf8_lossy(&bytes).into_owned()].iter().find_map(|text| {
        text.split(['\0', '"']).filter_map(|t| {
            let drive = t.find(":\\").filter(|&i| i > 0 && t.as_bytes()[i - 1].is_ascii_alphabetic())?;
            Some(PathBuf::from(&t[drive - 1..]))
        }).find(|f| f.is_absolute() && f.exists() && own(f))
    })
}

/// Whether the folder `p`, or the one the file `p` lies in, is the game's or its Data folder.
fn own(p: &Path) -> bool {
    let Some(d) = (if p.is_file() { p.parent() } else { Some(p) }) else { return false };
    [d.to_path_buf(), d.join("Data")].iter().any(|d| some(d))
}

/// The game, or a part of it, and not a mod: one that brings a FalloutNV.esm of its own has none of [`ARCHIVES`].
pub fn is_game(p: &Path) -> bool {
    let p = &named(p);
    if p.is_file() {
        // Any program in its folder (its launcher, NVSE's, a 4 GB patch's), and its plugin.
        let of_it = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) || p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("FalloutNV.esm"));
        return of_it && own(p) && (data_dir(p).is_some() || some_of_it(p).is_some_and(|d| ARCHIVES.iter().any(|a| d.join(a).is_file()))) || zip_of_it(p) || !packed(p).is_empty();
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

/// Smaller, a .7z or .rar is a mod's (a game's is of several GB), and is not opened to look.
const PACKED_LEAST: u64 = if cfg!(test) { 1 } else { 700 << 20 };

/// The files in the .7z or .rar file `p` if the game is in it, else none: their bytes and names.
pub fn packed(p: &Path) -> Vec<(u64, String)> {
    let kind = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z") || e.eq_ignore_ascii_case("rar"));
    if !kind || !p.metadata().is_ok_and(|m| m.is_file() && m.len() >= PACKED_LEAST) {
        return Vec::new();
    }
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rar")) {
        return rar(p).filter(|f| holds_it(f)).unwrap_or_default();
    }
    let Some(got) = tar(p).and_then(|mut t| t.arg("-tvf").arg("-").output().ok()) else { return Vec::new() };
    let files: Vec<(u64, String)> = String::from_utf8_lossy(&got.stdout).lines().filter_map(listed).collect();
    if holds_it(&files) { files } else { Vec::new() }
}

fn holds_it(files: &[(u64, String)]) -> bool {
    files.iter().filter_map(|f| f.1.rsplit('/').next()).any(|n| ARCHIVES.iter().any(|a| n.eq_ignore_ascii_case(a)))
}

/// The files in a .rar, by the heads that lie before each (`tar` unpacks a whole solid one to list it: minutes).
/// None for one of several volumes or with its names locked.
fn rar(p: &Path) -> Option<Vec<(u64, String)>> {
    use std::io::{Read, Seek, SeekFrom};
    fn number(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut v = 0;
        for k in 0..9 {
            let c = *b.get(*i)?;
            *i += 1;
            v |= u64::from(c & 127) << (7 * k);
            if c & 128 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut f = std::fs::File::open(p).ok()?;
    let mut head = Vec::new();
    f.by_ref().take(8).read_to_end(&mut head).ok()?;
    let five = head == *b"Rar!\x1a\x07\x01\0";
    if !five && !head.starts_with(b"Rar!\x1a\x07\0") {
        return None;
    }
    let (mut at, mut files) = (if five { 8u64 } else { 7 }, Vec::new());
    for _ in 0..1_000_000 {
        let mut b = Vec::new();
        f.seek(SeekFrom::Start(at)).ok()?;
        f.by_ref().take(70_000).read_to_end(&mut b).ok()?;
        if b.len() < 7 {
            break;
        }
        let mut file = |size: u64, name: &[u8]| files.push((size, String::from_utf8_lossy(name).replace('\\', "/")));
        if five {
            let mut i = 4;
            let size = number(&b, &mut i)?;
            let from = i as u64;
            let (kind, flags) = (number(&b, &mut i)?, number(&b, &mut i)?);
            if flags & 1 != 0 {
                number(&b, &mut i)?;
            }
            let data = if flags & 2 != 0 { number(&b, &mut i)? } else { 0 };
            match kind {
                1 if number(&b, &mut i)? & 1 != 0 => return None,
                2 => {
                    let (own, bytes) = (number(&b, &mut i)?, number(&b, &mut i)?);
                    number(&b, &mut i)?;
                    i += if own & 2 != 0 { 4 } else { 0 } + if own & 4 != 0 { 4 } else { 0 };
                    number(&b, &mut i)?;
                    number(&b, &mut i)?;
                    let len = usize::try_from(number(&b, &mut i)?).ok()?;
                    if own & 1 == 0 {
                        file(bytes, b.get(i..i.checked_add(len)?)?);
                    }
                }
                4 => return None,
                5 => break,
                _ => {}
            }
            at = at.checked_add(from)?.checked_add(size)?.checked_add(data)?;
        } else {
            let two = |i: usize| Some(u64::from(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?)));
            let four = |i: usize| Some(u64::from(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)));
            let (kind, flags, size) = (b[2], two(3)?, two(5)?);
            let mut data = if flags & 0x8000 != 0 { four(7)? } else { 0 };
            match kind {
                0x73 if flags & 0x81 != 0 => return None,
                0x74 => {
                    let large = flags & 0x100 != 0;
                    data = four(7)? | if large { four(32)? << 32 } else { 0 };
                    let bytes = four(11)? | if large { four(36)? << 32 } else { 0 };
                    let from = if large { 40 } else { 32 };
                    // (After a zero come the letters the first writing lacks.)
                    let name = b.get(from..from + two(26)? as usize)?.split(|c| *c == 0).next()?;
                    if flags & 0xe0 != 0xe0 {
                        file(bytes, name);
                    }
                }
                0x7b => break,
                _ => {}
            }
            if size < 7 {
                return None;
            }
            at = at.checked_add(size)?.checked_add(data)?;
        }
    }
    Some(files)
}

/// Windows' own `tar`, which reads .7z and .rar too, given `p` as its input (it opens no path with letters the
/// PC's code page lacks).
pub fn tar(p: &Path) -> Option<std::process::Command> {
    let windows = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).filter(|p| p.is_file());
    let mut c = std::process::Command::new(windows.unwrap_or_else(|| PathBuf::from("tar")));
    c.stdin(std::fs::File::open(p).ok()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window of its own (CREATE_NO_WINDOW).
        c.creation_flags(0x0800_0000);
    }
    Some(c)
}

/// A line of `tar -tv`: rights, links, owner, group, bytes, month, day, time, name. None for a folder.
fn listed(line: &str) -> Option<(u64, String)> {
    let (mut rest, mut size) = (line, None);
    for k in 0..8 {
        let (word, more) = rest.trim_start().split_once(' ')?;
        if k == 0 && !word.starts_with('-') {
            return None;
        }
        if k == 4 {
            size = word.parse().ok();
        }
        rest = more;
    }
    Some((size?, rest.trim().replace('\\', "/")))
}

/// What else `p` is, that is no game yet or none for this cooker, in words for the player.
pub fn hint(p: &Path) -> Option<&'static str> {
    let start = if p.is_file() { p.parent()?.to_path_buf() } else { p.to_path_buf() };
    let mut files: Vec<String> = Vec::new();
    for d in std::iter::once(start.clone()).chain(folders(&start).into_iter().take(200)) {
        files.extend(std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()));
    }
    let any = |f: &dyn Fn(&str) -> bool| files.iter().any(|n| f(n));
    let ours = |n: &str| named_so(Path::new(n)) || named_so(&start);
    if any(&|n| ["default.xex", "ps3_game", "ps3_disc.sfb"].contains(&n)) {
        return Some("This is the game for a console. The cooker needs the one for the PC.");
    }
    if any(&|n| ours(n) && (n.ends_with(".001") || n.ends_with(".r00") || n.ends_with(".z01") || n.contains(".part") && n.ends_with(".rar"))) {
        return Some("The game is packed there in several volumes. Unpack them with 7-Zip or WinRAR (open the first one), then choose the folder that makes.");
    }
    // (`tar` does not read names in letters the PC's code page lacks; whatever else it could be, this one was not read.)
    if any(&|n| ours(n) && (n.ends_with(".7z") || n.ends_with(".rar"))) {
        return Some("There is a .7z or .rar file there that may hold the game, but Windows cannot read what is in it. Unpack it with 7-Zip or WinRAR, then choose the folder that makes.");
    }
    if any(&|n| ours(n) && (n.ends_with(".exe") && (n.starts_with("setup") || n.contains("install")) || [".iso", ".img", ".mdf", ".nrg"].iter().any(|e| n.ends_with(e)))) {
        return Some("There is an installer or a disc of the game there. Install the game with it, then choose the folder it was installed into.");
    }
    None
}

/// Three files of each archive that no other has.
const INSIDE: [(&str, [&str; 3]); 15] = [
    ("Fallout - Meshes.bsa", ["meshes/armor/enclaveofficer/go.nif", "meshes/characters/_male/idleanims/floorbedleftenter.kf", "meshes/architecture/urban/signage/streetsigns/streetsigngtblanchardblvd.nif"]),
    ("Fallout - Textures.bsa", ["textures/armor/ncr_civillian/ncr_civacces_n.dds", "textures/characters/bodymods/falloutnv.esm/000fe9a4modbodymale.dds", "textures/dlc03/architecture/military base/concretebasequad01.dds"]),
    ("Fallout - Textures2.bsa", ["textures/interface/icons/pipboyimages_small/items_small/glow_items_laser_rifle_scope.dds", "textures/terminals/nv_playingcards/deckb/cardb_c04.dds", "textures/weapons/1handpistol/1stpersonlaserpistolunique_n.dds"]),
    ("Fallout - Misc.bsa", ["menus/roulette_menu.xml", "menus/prefabs/button_companion_wheel.xml", "menus/generic/skill_perk.xml"]),
    ("Fallout - Sound.bsa", ["sound/fx/phy/weapon/casing_pistol/wpn_casings_pistollarge_06.wav", "sound/fx/ui/items/ammo/bbs/up/ui_items_ammo_bbs_up_01.wav", "sound/fx/npc/mantis/foot_right/fst_mantis_11.wav"]),
    ("Fallout - Voices1.bsa", ["sound/voice/falloutnv.esm/robotprotectron/genericrob_normaltocombat_000819f4_1.ogg", "sound/voice/falloutnv.esm/maleuniquedocmitchell/genericadu_alerttonormal_0017527e_1.lip", "sound/voice/falloutnv.esm/maleold01/vfreeformv_vfreeformvault2_000f28e9_1.lip"]),
    ("DeadMoney - Main.bsa", ["textures/nvdlc01/clutter/signs/nvdlc01vdstarsign_n.dds", "sound/voice/deadmoney.esm/nvdlc01creatureuniquegod/nvdlc01dog_nvdlc01dogdialo_00012a93_3.ogg", "sound/voice/deadmoney.esm/nvdlc01femaleuniquechristine/nvdlc01chr_nvdlc01christin_00011c21_1.ogg"]),
    ("HonestHearts - Main.bsa", ["sound/voice/honesthearts.esm/nvdlc02whitelegsfemale/nvdlc02whi_attack_000102f9_1.ogg", "sound/voice/honesthearts.esm/nvdlc02maleuniquejoshua/nvdlc02end_nvdlc02endingjo_0001010f_3.lip", "meshes/landscape/lod/nvdlc02zioncanyon/nvdlc02zioncanyon.level4.x-16.y-32.nif"]),
    ("OldWorldBlues - Main.bsa", ["meshes/nvdlc03/clutter/posters/nvdlc03ralphieposter.nif", "sound/voice/oldworldblues.esm/nvdlc03muggyvoicesinkmale/nvdlc03end_nvdlc03endingsl_00016008_3.lip", "sound/voice/oldworldblues.esm/nvdlc03maleuniquemobius/nvdlc03dia_greeting_00013f1b_1.lip"]),
    ("LonesomeRoad - Main.bsa", ["meshes/nvdlc04/dungeons/silo/nvdlc04_silokit-wallwindow06.nif", "sound/voice/lonesomeroad.esm/nvdlc04maleuniqueulysses/nvdlc04dia_nvdlc04dialogue_0000d9dd_1.lip", "meshes/nvdlc04/architecture/freeway/nvdlc04overpasssectionb02_lod.nif"]),
    ("GunRunnersArsenal - Main.bsa", ["textures/nvdlc05/weapons/2handrifle/nvdlc05uniquebrushgunsaddle_n.dds", "meshes/nvdlc05/weapons/1handpistol/plasmadefender13.nif", "textures/nvdlc05/weapons/1handpistol/nvdlc051stpersonweap10mmsmgnew.dds"]),
    ("CaravanPack - Main.bsa", ["textures/nvdlcpre3/armor/preordleather/preordleatherarmor_fn.dds", "textures/nvdlcpre3/interface/icons/pipboyimages/apparel/apparel_lightweight_leather_armor.dds", "meshes/nvdlcpre3/armor/preordleather/preordleatherarmor.nif"]),
    ("ClassicPack - Main.bsa", ["textures/nvdlcpre1/armor/preordvault/vault13f.dds", "meshes/nvdlcpre1/clutter/canteen/v13canteen.nif", "textures/nvdlcpre1/weapons/1handpistol/1stperson10mmuniqpistol.dds"]),
    ("MercenaryPack - Main.bsa", ["textures/nvdlcpre4/interface/icons/pipboyimages/weapons/weapons_grenade_rifle.dds", "textures/nvdlcpre4/weapons/2handrifle/grenaderiflemerc.dds", "meshes/nvdlcpre4/armor/preordmetal/preordltmetalarmor.nif"]),
    ("TribalPack - Main.bsa", ["meshes/nvdlcpre2/armor/preordarmortribalraiding/outfit_go.nif", "textures/nvdlcpre2/armor/preordarmortribalraiding/outfitf.dds", "textures/nvdlcpre2/weapons/1handmelee/machete_n.dds"]),
];

/// Whether the files of `archive` lie loose in `data`: it was taken apart. (A mod that brings one of the three has not
/// another.)
pub fn taken_apart(data: &Path, archive: &str) -> bool {
    INSIDE.iter().any(|(a, files)| a.eq_ignore_ascii_case(archive) && files.iter().filter(|f| data.join(f).is_file()).count() > 1)
}

/// Lays three files of `archive` loose in `data`.
#[cfg(test)]
pub fn take_apart(data: &Path, archive: &str) {
    for f in INSIDE.iter().filter(|(a, _)| *a == archive).flat_map(|(_, f)| f) {
        std::fs::create_dir_all(data.join(f).parent().unwrap()).unwrap();
        std::fs::write(data.join(f), "").unwrap();
    }
}

fn whole(data: &Path) -> bool {
    data.join("FalloutNV.esm").is_file() && ARCHIVES[..2].iter().all(|a| data.join(a).is_file() || taken_apart(data, a))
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
    find_game_registry_or_steam(false).pop().or_else(|| find_game_epic(false).pop()).or_else(|| lying_about(&places(), false).pop())
}

/// Every whole copy of the game on this PC that is found in those places, each once: the shops' own first.
pub fn games() -> Vec<PathBuf> {
    let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
    for d in find_game_registry_or_steam(true).into_iter().chain(find_game_epic(true)).chain(lying_about(&places(), true)) {
        // (The same folder by another name: a link, another case.)
        let real = d.canonicalize().unwrap_or_else(|_| d.clone());
        if !out.iter().any(|o| o.0 == real) {
            out.push((real, d));
        }
    }
    out.into_iter().map(|o| o.1).collect()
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

/// A whole game in one of `places`, or `all` there are: under a folder that is named like it, so that not all of a PC
/// is gone through.
fn lying_about(places: &[PathBuf], all: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in places {
        let first = if named_so(p) { vec![p.clone()] } else { folders(p) };
        let second = first.iter().filter(|d| !named_so(d)).flat_map(|d| folders(d));
        let named = first.iter().cloned().chain(second).filter(|d| named_so(d));
        out.extend(named.filter_map(|d| data_dir(&d)).take(if all { usize::MAX } else { 1 }));
        if !all && !out.is_empty() {
            break;
        }
    }
    out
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
fn find_game_epic(all: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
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
                out.push(d);
                if !all {
                    return out;
                }
            }
        }
    }
    let drives = ["C", "D", "E", "F"];
    for drive in drives {
        for sub in [r"Program Files\Epic Games", "Epic Games"] {
            for name in ["FalloutNewVegas", "Fallout New Vegas", "FalloutNV"] {
                if let Some(d) = data_dir(&PathBuf::from(format!(r"{drive}:\{sub}\{name}"))) {
                    out.push(d);
                    if !all {
                        return out;
                    }
                }
            }
        }
    }
    out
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
fn find_game_registry_or_steam(all: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let keys = [
        (r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\FalloutNV", "Installed Path"),
        (r"HKLM\SOFTWARE\Bethesda Softworks\FalloutNV", "Installed Path"),
        (r"HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\1454587428", "path"),
        (r"HKLM\SOFTWARE\GOG.com\Games\1454587428", "path"),
    ];
    for (key, value) in keys {
        if let Some(d) = reg_value(key, value).and_then(|p| data_dir(Path::new(&p))) {
            out.push(d);
            if !all {
                return out;
            }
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
            let editions = editions.iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(NAME)));
            out.extend(editions.filter_map(|p| data_dir(p)).take(if all { usize::MAX } else { 1 }));
            if !all && !out.is_empty() {
                return out;
            }
        }
    }
    out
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
        assert_eq!(lying_about(&[top.join("nothing"), top.join("Загрузки")], false), [odd.join("Data")]);
        // All of them: the same copy by two of the places is told twice here, and made one in games().
        assert_eq!(lying_about(&[top.join("Загрузки"), top.join("Загрузки")], true).len(), 2);
        // What is dropped on the cooker besides folders: programs beside the game's, shortcuts, a path in quotes.
        std::fs::write(odd.join("nvse_loader.exe"), "MZ").unwrap();
        assert!(is_game(&odd.join("nvse_loader.exe")));
        assert!(is_game(Path::new(&format!("\"{}\"", odd.display()))));
        let exe = odd.join("nvse_loader.exe").canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let wide: Vec<u8> = format!("L\0{exe}\0").encode_utf16().flat_map(u16::to_le_bytes).collect();
        for (n, head) in [("even.lnk", vec![0u8; 4]), ("odd.lnk", vec![0u8; 5])] {
            let l = top.join(n);
            std::fs::write(&l, [head, wide.clone()].concat()).unwrap();
            assert_eq!(named(&l), PathBuf::from(&exe));
            assert!(is_game(&l));
        }
        let other = top.join("other.lnk");
        std::fs::write(&other, r"C:\Windows\explorer.exe").unwrap();
        assert!(!is_game(&other) && named(&other) == other);
        // What is no game to cook from says so.
        assert!(hint(&top.join("Epic")).is_none());
        put("Fallout New Vegas GOG", &["setup_fallout_new_vegas_1.4.exe", "setup_fallout_new_vegas_1.4-1.bin"]);
        assert!(hint(&top.join("Fallout New Vegas GOG")).unwrap().contains("installer"));
        put("FNV rar", &["game.part1.rar", "game.part2.rar"]);
        assert!(hint(&top.join("FNV rar")).unwrap().contains("volumes"));
        put("Скачано", &["Fallout_New_Vegas.7z"]);
        assert!(hint(&top.join("Скачано")).unwrap().contains("7-Zip"));
        put("Xbox", &["default.xex"]);
        assert!(hint(&top.join("Xbox")).unwrap().contains("console"));
        // Taken apart, and a part of one.
        put("Apart", &["FalloutNV.exe"]);
        put("Apart/Data", &["FalloutNV.esm"]);
        assert!(data_dir(&top.join("Apart")).is_none() && some_of_it(&top.join("Apart")).is_some());
        // (Loose files of a mod are not the game's.)
        put("Apart/Data/meshes/actors", &["a.nif"]);
        put("Apart/Data/textures/armor/ncr_civillian", &["ncr_civacces_n.dds"]);
        take_apart(&top.join("Apart/Data"), ARCHIVES[0]);
        assert!(data_dir(&top.join("Apart")).is_none());
        take_apart(&top.join("Apart/Data"), ARCHIVES[1]);
        assert!(data_dir(&top.join("Apart")).is_some());
        put("Part/x/Data", &["Fallout - Sound.bsa"]);
        assert!(data_dir(&top.join("Part")).is_none() && is_game(&top.join("Part")));
        assert_eq!(some_of_it(&top.join("Part")), Some(top.join("Part/x/Data")));
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn a_line_of_tars_list() {
        let l = "-rw-r--r--  0 0      0   245650747 Jan  1  2024 My games/Fallout NV/Data/Fallout - Meshes.bsa";
        assert_eq!(listed(l), Some((245_650_747, "My games/Fallout NV/Data/Fallout - Meshes.bsa".to_string())));
        assert_eq!(listed("drwxr-xr-x  0 0      0           0 Jan  1  2024 Data/"), None);
        assert_eq!(listed("tar: broken"), None);
    }

    /// Files as WinRAR 7 and WinRAR 4 write them: a folder and a file in it, stored.
    #[test]
    fn the_files_in_a_rar() {
        // (In a folder of its own: the tests beside this one look through the one above theirs.)
        let own = std::env::temp_dir().join(format!("nvv-rar-{}", std::process::id()));
        std::fs::create_dir_all(&own).unwrap();
        let f = own.join("game.rar");
        let mut five = b"Rar!\x1a\x07\x01\0\x33\x92\xb5\xe5\x0a\x01\x05\x06\0\x05\x01\x01\x80\x80\0\x4a\x66\x77\x50\x37\x02\x03\x0b\x84\0\x04\x84\0\x20\x95\x5d\xf8\x77\x80\0\0\x1b".to_vec();
        five.extend("Игра/Data/FalloutNV.esm".as_bytes());
        five.extend(b"\x0a\x03\x02\x40\xa9\xc2\x73\x92\x95\xdd\x01aaa\x0a\x39\xa4\xf4\x9f\x1e\x02\x03\x0b\0\x01\0\x10\x80\0\0\x08");
        five.extend("Игра".as_bytes());
        five.extend(b"\x0a\x03\x02\x63\xf7\xc2\x73\x92\x95\xdd\x01\x1d\x77\x56\x51\x03\x05\x04\0");
        std::fs::write(&f, &five).unwrap();
        assert_eq!(rar(&f), Some(vec![(4, "Игра/Data/FalloutNV.esm".to_string())]));
        // (Broken off in a head.)
        std::fs::write(&f, &five[..50]).unwrap();
        assert_eq!(rar(&f), None);
        let block = |kind: u8, flags: u16, body: &[u8]| [&[0, 0, kind], &flags.to_le_bytes()[..], &(7 + body.len() as u16).to_le_bytes()[..], body].concat();
        let name = b"FNV\\Data\\Fallout - Meshes.bsa";
        let file = [&3u32.to_le_bytes()[..], &5u32.to_le_bytes(), &[2, 0, 0, 0, 0, 0, 0, 0, 0, 29, 0x30], &(name.len() as u16).to_le_bytes(), &[0; 4], name].concat();
        let four = [b"Rar!\x1a\x07\0".to_vec(), block(0x73, 0, &[0; 6]), block(0x74, 0x8000, &file), b"abc".to_vec(), block(0x7b, 0, &[])].concat();
        std::fs::write(&f, &four).unwrap();
        assert_eq!(packed(&f), [(5, "FNV/Data/Fallout - Meshes.bsa".to_string())]);
        let volume = [b"Rar!\x1a\x07\0".to_vec(), block(0x73, 1, &[0; 6]), four[20..].to_vec()].concat();
        std::fs::write(&f, volume).unwrap();
        assert_eq!(rar(&f), None);
        std::fs::remove_dir_all(&own).unwrap();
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
