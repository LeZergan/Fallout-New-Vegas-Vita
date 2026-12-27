// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! `nvv-actors --more-sounds`: the sounds the game's records and clips name that no other step
//! cooks (a creature's growl as it idles and as it notices someone, a container's lid, a door
//! that closes, a shot from far off, a Securitron's wheel, what plays by itself in the
//! wasteland), each with who names it, so that a later version of the game plays them without
//! another cook: `sound/more_sounds.txt`.
//!
//! - `<SOUN> <min> <max> <file,file...>`: a sound, as in `script_sounds.txt`;
//! - `by <record> <form> <field> <SOUN>...`: who names it ([`FIELDS`]); a field that holds
//!   several things has the place in it, `DATA+40`; a creature's is its CSDT type (4 idle, 5
//!   aware, 9 weapon, 12 to 19 auxiliary [documented: xEdit's CREA definition]), those it has
//!   itself: one without looks at the creature its CSCR names, `like <form> <form>`;
//! - `region <REGN> <SOUN> <flags> <chance>`: what a region sounds like (RDSD, rows of 12 bytes: the sound, when
//!   (1 pleasant, 2 cloudy, 4 rainy, 8 snowy), and how often [documented: xEdit's REGN definition]);
//! - `clip <file in actors/anims> <seconds> <SOUN> <seconds> <SOUN>...`: the `Sound:` text keys
//!   of a cooked clip, seconds from its start (NVForever fnv-actor anim_sounds.rs).

use crate::Out;
use fnv_esm::LoadOrder;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const FILE: &str = "more_sounds.txt";

/// Where records name sounds, by the places in the subrecord [documented: xEdit's definitions
/// for Fallout: New Vegas; observed: each place names a SOUN in FalloutNV.esm]. The items' (YNAM,
/// ZNAM, ENIT), the explosions', the notes' and most of a weapon's own are in the other lists.
pub const FIELDS: [(&[u8; 4], &[u8; 4], &[usize]); 21] = [
    (b"CONT", b"SNAM", &[0]),
    (b"CONT", b"QNAM", &[0]),
    (b"DOOR", b"SNAM", &[0]),
    (b"DOOR", b"ANAM", &[0]),
    (b"ACTI", b"SNAM", &[0]),
    (b"ACTI", b"VNAM", &[0]),
    (b"TACT", b"SNAM", &[0]),
    (b"WEAP", b"SNAM", &[0]),
    (b"WEAP", b"UNAM", &[0]),
    (b"WEAP", b"NAM6", &[0]),
    (b"PROJ", b"DATA", &[40, 56, 60]),
    (b"MGEF", b"DATA", &[40, 44, 48, 52]),
    (b"IPCT", b"SNAM", &[0]),
    (b"IPCT", b"NAM1", &[0]),
    (b"ARMO", b"SNAM", &[0]),
    (b"ASPC", b"SNAM", &[0]),
    (b"WATR", b"SNAM", &[0]),
    (b"MSTT", b"SNAM", &[0]),
    (b"IMAD", b"RDSD", &[0]),
    (b"MSET", b"HNAM", &[0]),
    (b"MSET", b"INAM", &[0]),
];
/// A creature's sounds that `actors/sounds.txt`, the footsteps and `ambient.txt` have: its
/// steps, its attack, hurt and death, its loops.
const HAD: [u32; 9] = [0, 1, 2, 3, 6, 7, 8, 10, 11];

fn word(d: &[u8], at: usize) -> Option<u32> {
    d.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The `Sound:` keys of a clip's file: when, and the SOUN's editor ID in lower case.
fn keys(bytes: &[u8], schema: &fnv_nif::schema::Schema) -> Vec<(f32, String)> {
    let Ok(file) = fnv_nif::file::NifFile::parse(bytes, Some(schema)) else { return Vec::new() };
    let dec = fnv_nif::scene::Decoded::new(&file, bytes, schema);
    let Some(seq) = fnv_nif::anim::sequences(&file, &dec).into_iter().next() else { return Vec::new() };
    let mut found: Vec<(f32, String)> = Vec::new();
    for (t, text) in &seq.text_keys {
        found.extend(text.split(['\r', '\n']).filter_map(named).map(|n| ((t - seq.start_time).max(0.0), n)));
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found
}

/// The editor ID a line of a text key names. (A node may follow it.)
fn named(line: &str) -> Option<String> {
    let line = line.trim();
    line.get(..6).filter(|p| p.eq_ignore_ascii_case("sound:"))?;
    line[6..].split_whitespace().next().map(str::to_ascii_lowercase)
}

pub fn cook(lo: &LoadOrder, out: &mut Out) -> String {
    let mut ids: Vec<u32> = lo.index.keys().copied().collect();
    ids.sort_unstable();
    let is_sound = |g: u32| lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN");
    let mut by: Vec<(String, Vec<u32>)> = Vec::new();
    let mut like = String::new();
    let mut regions: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut names: HashMap<String, u32> = HashMap::new();
    for id in ids {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { continue };
        let sig = &rec.header.sig;
        if !([b"SOUN", b"CREA", b"REGN"].contains(&sig) || FIELDS.iter().any(|f| f.0 == sig)) {
            continue;
        }
        let Ok(subs) = rec.subrecords() else { continue };
        let sound = |d: &[u8], at: usize| word(d, at).and_then(|l| lo.to_global(pi, l)).filter(|&g| is_sound(g));
        if sig == b"SOUN" {
            if let Some(s) = subs.iter().find(|s| &s.sig == b"EDID") {
                names.insert(s.data.split(|b| *b == 0).next().unwrap_or(&[]).iter().map(|&b| (b as char).to_ascii_lowercase()).collect(), id);
            }
            continue;
        }
        if sig == b"REGN" {
            for row in subs.iter().filter(|s| &s.sig == b"RDSD").flat_map(|s| s.data.chunks_exact(12)) {
                if let (Some(g), Some(when), Some(chance)) = (sound(row, 0), word(row, 4), word(row, 8)) {
                    regions.push((id, g, when, chance));
                }
            }
            continue;
        }
        let mut mine: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        if sig == b"CREA" {
            let mut kind = None;
            for s in &subs {
                match &s.sig {
                    b"CSDT" => kind = word(&s.data, 0),
                    b"CSDI" => {
                        if let (Some(k), Some(g)) = (kind.filter(|k| !HAD.contains(k)), sound(&s.data, 0)) {
                            mine.entry(k.to_string()).or_default().push(g);
                        }
                    }
                    b"CSCR" => {
                        if let Some(g) = word(&s.data, 0).and_then(|l| lo.to_global(pi, l)).filter(|&g| g != id) {
                            like += &format!("like {id:08X} {g:08X}\n");
                        }
                    }
                    _ => {}
                }
            }
        }
        for (_, field, places) in FIELDS.iter().filter(|f| f.0 == sig) {
            for s in subs.iter().filter(|s| s.sig == **field) {
                for &at in *places {
                    if let Some(g) = sound(&s.data, at) {
                        let field = String::from_utf8_lossy(*field);
                        mine.entry(if at == 0 { field.into_owned() } else { format!("{field}+{at}") }).or_default().push(g);
                    }
                }
            }
        }
        let sig = String::from_utf8_lossy(sig).into_owned();
        by.extend(mine.into_iter().map(|(field, sounds)| (format!("{sig} {id:08X} {field}"), sounds)));
    }

    // The clips there are (the cook's own, and the plain game's under one of mods).
    let there = |out: &Out, n: &str| {
        let below = nvv_cook::over::over().map(|o| o.base.clone());
        nvv_cooked::texpak::has_actor_file(&out.dir, "anims", n) || below.is_some_and(|b| nvv_cooked::texpak::has_actor_file(&b, "anims", n))
    };
    let mut clips: Vec<(String, Vec<(f32, u32)>)> = Vec::new();
    for path in out.vfs.list("meshes\\").into_iter().filter(|p| p.ends_with(".kf")) {
        // (A shot's is sampled finer, in a file of its own.)
        let files: Vec<String> = [crate::short_hash(&path), crate::short_hash(&format!("{path}|30"))].into_iter().map(|h| format!("{h}.nvk")).filter(|n| there(out, n)).collect();
        if files.is_empty() {
            continue;
        }
        let Some(bytes) = out.vfs.read(&path) else { continue };
        if !bytes.windows(6).any(|w| w.eq_ignore_ascii_case(b"sound:")) {
            continue;
        }
        let keys: Vec<(f32, u32)> = keys(&bytes, &out.schema).into_iter().filter_map(|(t, n)| names.get(&n).map(|&g| (t, g))).collect();
        if !keys.is_empty() {
            clips.extend(files.into_iter().map(|f| (f, keys.clone())));
        }
    }

    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let all: BTreeSet<u32> = by.iter().flat_map(|b| b.1.iter().copied()).chain(regions.iter().map(|r| r.1)).chain(clips.iter().flat_map(|c| c.1.iter().map(|k| k.1))).collect();
    let mut cooked = BTreeSet::new();
    let mut text = String::new();
    for &s in &all {
        if let Some(line) = crate::sound_files(lo, out, s, &mut cache, &listing) {
            text += &format!("{s:08X} {line}\n");
            cooked.insert(s);
        }
    }
    let (mut who, mut played) = (0, 0);
    for (whose, sounds) in &by {
        let there: String = sounds.iter().filter(|s| cooked.contains(s)).map(|s| format!(" {s:08X}")).collect();
        if !there.is_empty() {
            text += &format!("by {whose}{there}\n");
            who += 1;
        }
    }
    text += &like;
    for (region, s, when, chance) in regions.iter().filter(|r| cooked.contains(&r.1)) {
        text += &format!("region {region:08X} {s:08X} {when:X} {chance}\n");
    }
    for (clip, keys) in &clips {
        let there: String = keys.iter().filter(|k| cooked.contains(&k.1)).map(|(t, s)| format!(" {t:.3} {s:08X}")).collect();
        if !there.is_empty() {
            text += &format!("clip {clip}{there}\n");
            played += 1;
        }
    }
    let dir = out.dir.join("sound");
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(FILE), &text)) {
        eprintln!("more sounds: {e}");
        std::process::exit(1);
    }
    format!("more sounds: {} named, {} cooked ({} without a file), by {who} records and {played} clips", all.len(), cooked.len(), all.len() - cooked.len())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_key_names_a_sound_before_a_node() {
        use super::named;
        assert_eq!(named(" Sound: NPCDogSniff Bip01 Head "), Some("npcdogsniff".into()));
        assert_eq!(named("sound:FXa"), Some("fxa".into()));
        assert_eq!((named("Hit"), named("Sound: "), named("звук: а")), (None, None, None));
    }
}
