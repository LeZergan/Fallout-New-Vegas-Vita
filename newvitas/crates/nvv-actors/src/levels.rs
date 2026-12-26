//! `nvv-actors --levels`: how loud each sound is, `sound/levels.txt`. Every SOUN has a static
//! attenuation and a curve over its distances (TESSound::Load @fnv 0x005e3160,
//! fallout_shared/tessound.cpp; the BSGameSound's iStaticAttenuation, include/BSGameSound.h).
//! Without them a neon sign, 44 to 57 dB down in the game, buzzed at eight tenths of its
//! file's full volume (user's playtest 2026-12-26). Lines:
//!
//! - `S <SOUN> <flags> <dB> [<c0>,..,<c4>]`: a sound; the curve where it is not the usual one.
//! - `F <file> <dB> [<curve>]`: a file in `sound/`, for those who know no more of it (the middle
//!   one of the sounds it is in).
//! - `W <WEAP> <kind> <dB> <min> <max> <files> [<curve>]`: a weapon's sound, for its own kinds
//!   (`sound` lines of `weapon/<id>.txt`) and `loop` (NAM7, on while it is fired), `fire3d`
//!   (SNAM, as others hear it) and `silenced3d` (WMS1), whose files are cooked here.
//! - `spin <WEAP> <fire> <loop>`: the text keys its attack clip goes round between while it is
//!   fired (`2hhattackspin.kf`), seconds from its start.

use crate::Out;
use fnv_esm::LoadOrder;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The curve of most sounds, percent [NVForever fnv_combat::fx `DEFAULT_ATTENUATION_CURVE`].
const USUAL: [i16; 5] = [100, 50, 20, 5, 0];
/// SNDD flags: Loop [documented: xEdit].
const LOOP: u32 = 0x10;

struct Level {
    flags: u32,
    db: f32,
    curve: [i16; 5],
}

fn level_of(lo: &LoadOrder, soun: u32) -> Option<Level> {
    let (_, rec) = fnv_world::fields::winner(lo, soun).filter(|(_, r)| &r.header.sig == b"SOUN")?;
    let subs = rec.subrecords().ok()?;
    let data = &subs.iter().find(|s| &s.sig == b"SNDD" || &s.sig == b"SNDX")?.data;
    let short = |d: &[u8], at: usize| d.get(at..at + 2).map(|b| i16::from_le_bytes([b[0], b[1]]));
    let flags = data.get(4..8).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let curve_in = |d: &[u8], at: usize| -> Option<[i16; 5]> {
        let mut c = [0; 5];
        for (k, v) in c.iter_mut().enumerate() {
            *v = short(d, at + k * 2)?.clamp(0, 100);
        }
        Some(c)
    };
    // The newer record holds the curve itself, the older beside it (ANAM).
    let curve = curve_in(data, 12).filter(|_| data.len() >= 36).or_else(|| subs.iter().find(|s| &s.sig == b"ANAM").and_then(|s| curve_in(&s.data, 0))).unwrap_or(USUAL);
    Some(Level { flags, db: f32::from(short(data, 8).unwrap_or(0)).clamp(0.0, 10_000.0) / 100.0, curve })
}

/// Whether a sound's files have a part to go round in (a WAV's `smpl` chunk with a loop, the
/// one `nvv_audio` plays round) [documented: the RIFF WAVE sampler chunk].
fn turns_round(lo: &LoadOrder, out: &mut Out, soun: u32, listing: &[String]) -> bool {
    let Some((_, _, files)) = crate::sound_sources(lo, soun, listing) else { return false };
    files.iter().any(|f| crate::either_kind(f).into_iter().find_map(|f| out.vfs.read(&f)).is_some_and(|b| loop_points(&b)))
}

fn loop_points(wav: &[u8]) -> bool {
    let word = |at: usize| wav.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if wav.get(..4) != Some(b"RIFF") || wav.get(8..12) != Some(b"WAVE") {
        return false;
    }
    let mut at = 12;
    while let (Some(name), Some(len)) = (wav.get(at..at + 4), word(at + 4)) {
        if name == b"smpl" {
            // 36 bytes of the sampler, its loops counted at 28, then the first one's id and
            // kind, start and end.
            return len >= 60 && word(at + 8 + 28).is_some_and(|n| n > 0) && word(at + 8 + 44) < word(at + 8 + 48);
        }
        at += 8 + len + (len & 1);
    }
    false
}

fn curve_text(c: [i16; 5]) -> String {
    if c == USUAL { String::new() } else { format!(" {}", c.map(|v| v.to_string()).join(",")) }
}

pub fn cook(lo: &LoadOrder, combat: &fnv_combat::data::CombatForms, out: &mut Out) -> String {
    let listing = out.vfs.list("sound\\");
    let known: HashSet<&str> = listing.iter().map(|s| s.as_str()).collect();
    let mut text = String::from("levels 1\n");
    let mut ids: Vec<u32> = lo.index.keys().copied().filter(|&i| lo.winner(i).is_some_and(|(_, r)| &r.header.sig == b"SOUN")).collect();
    ids.sort_unstable();
    let mut by_file: BTreeMap<String, Vec<(f32, [i16; 5])>> = BTreeMap::new();
    for &id in &ids {
        let Some(l) = level_of(lo, id) else { continue };
        text += &format!("S {id:08X} {:X} {:.2}{}\n", l.flags, l.db, curve_text(l.curve));
        let Some((_, _, files)) = crate::sound_sources(lo, id, &listing) else { continue };
        for f in files {
            if let Some(f) = crate::either_kind(&f).into_iter().find(|f| known.contains(f.as_str())) {
                by_file.entry(crate::sound_name(&f)).or_default().push((l.db, l.curve));
            }
        }
    }
    let files = by_file.len();
    for (f, mut of) in by_file {
        of.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (db, curve) = of[(of.len() - 1) / 2];
        text += &format!("F {f} {db:.2}{}\n", curve_text(curve));
    }
    let (mut cache, mut weapons, mut spins) = (HashMap::new(), 0, 0);
    let mut ids: Vec<u32> = combat.weapons.keys().map(|w| w.0).collect();
    ids.sort_unstable();
    for id in ids {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { continue };
        let Ok(subs) = rec.subrecords() else { continue };
        let sub = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).and_then(|s| s.data.get(..4)).and_then(|b| fnv_world::fields::global(lo, pi, u32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        let mut line = |kind: &str, soun: Option<u32>, out: &mut Out| {
            let Some(s) = soun else { return };
            let (Some(l), Some(found)) = (level_of(lo, s), crate::sound_files(lo, out, s, &mut cache, &listing)) else { return };
            text += &format!("W {id:08X} {kind} {:.2} {found}{}\n", l.db, curve_text(l.curve));
            weapons += 1;
        };
        let own = sub(b"XNAM");
        line("fire", own, out);
        line("fire3d", sub(b"SNAM"), out);
        line("fire_silenced", sub(b"WMS2").or_else(|| sub(b"WMS1")), out);
        line("silenced3d", sub(b"WMS1"), out);
        line("dry", sub(b"TNAM"), out);
        line("equip", sub(b"NAM9"), out);
        line("unequip", sub(b"NAM8"), out);
        // The attack's own sound (TESObjectWEAP::pAttackLoop, include/TESObjectWEAP.h +0x228):
        // one that does not loop is a blow's (the power fists have no other). The minigun's and
        // the flamer's records are not marked to loop: the points are in their files.
        if let Some(s) = sub(b"NAM7") {
            let loops = level_of(lo, s).is_some_and(|l| l.flags & LOOP != 0) || turns_round(lo, out, s, &listing);
            if loops || own.is_none() {
                line(if loops { "loop" } else { "fire" }, Some(s), out);
            }
        }
        let w = &combat.weapons[&fnv_sim::FormId(id)];
        if w.automatic {
            if let Some((fire, again)) = crate::firstperson::spin_keys(out, w) {
                text += &format!("spin {id:08X} {fire:.4} {again:.4}\n");
                spins += 1;
            }
        }
    }
    let dir = out.dir.join("sound");
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("levels.txt"), &text)) {
        return format!("levels: {e}");
    }
    format!("levels: {} sounds, {files} files, {weapons} sounds of weapons, {spins} that spin up", text.lines().filter(|l| l.starts_with("S ")).count())
}

#[cfg(test)]
mod tests {
    use super::loop_points;

    fn wav(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WAVE".to_vec();
        for (name, d) in chunks {
            b.extend_from_slice(*name);
            b.extend_from_slice(&(d.len() as u32).to_le_bytes());
            b.extend_from_slice(d);
            b.resize(b.len() + (d.len() & 1), 0);
        }
        b
    }

    #[test]
    fn a_wav_with_loop_points_goes_round() {
        let smpl = |loops: u32, start: u32, end: u32| {
            let mut d = vec![0; 60];
            d[28..32].copy_from_slice(&loops.to_le_bytes());
            d[44..48].copy_from_slice(&start.to_le_bytes());
            d[48..52].copy_from_slice(&end.to_le_bytes());
            d
        };
        assert!(loop_points(&wav(&[(b"data", vec![0; 5]), (b"smpl", smpl(1, 10, 90))])));
        assert!(!loop_points(&wav(&[(b"data", vec![0; 5]), (b"smpl", smpl(0, 10, 90))])));
        assert!(!loop_points(&wav(&[(b"data", vec![0; 5])])));
        assert!(!loop_points(b"OggS"));
        assert!(!loop_points(&wav(&[(b"smpl", vec![0; 20])])));
    }
}
