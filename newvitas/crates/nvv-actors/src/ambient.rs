//! `nvv-actors --ambient`: the world's own sounds (NVForever ambient.rs; docs/spec-notes
//! audio.md §5, §6), cooked into `sound/ambient.txt`:
//!
//! - the sounds, as `script_sounds.txt` has them: `<SOUN> <min> <max> <file,file...>`;
//! - `flags <SOUN> <SNDD flags> <RNAM chance %> <start hour> <stop hour>` [documented:
//!   xEdit SOUN `SNDD`, `RNAM`; the hours as NVForever fx.rs reads them];
//! - `mark <ref> <place> <x> <y> <z> <SOUN> <initially disabled 0/1>`: every reference
//!   whose base is a SOUN that loops or plays at random, in a cooked place (`W<world>` or
//!   `I<cell>`) [NVForever fnv_world::audio::markers];
//! - `space <ASPC> <dawn> <afternoon> <dusk> <night>`: the acoustic spaces' background
//!   loops (SOUN or `-`) [NVForever fnv_world::audio::AcousticSpace];
//! - `icell <cell> <ASPC>` and `xcell <world> <x> <y> <ASPC>`: the space of each interior
//!   and exterior cell (CELL `XCAS`).

use crate::Out;
use fnv_esm::{LoadOrder, Schema};
use fnv_world::index::WorldIndex;
use std::collections::{BTreeSet, HashMap, HashSet};

/// SNDD flag bits [documented: xEdit wbDefinitionsFNV.pas SOUN].
pub const PLAY_AT_RANDOM: u32 = 1 << 1;
pub const LOOP: u32 = 1 << 4;

/// The SNDD flags, RNAM chance and hours of SOUN `s`.
fn sound_data(lo: &LoadOrder, s: u32) -> Option<(u32, u8, f32, f32)> {
    let (_, rec) = fnv_world::fields::winner(lo, s)?;
    let subs = rec.subrecords().ok()?;
    let d = subs.iter().find(|x| &x.sig == b"SNDD" || &x.sig == b"SNDX")?;
    let flags = u32::from_le_bytes(d.data.get(4..8)?.try_into().ok()?);
    let (stop, start) = (*d.data.get(10).unwrap_or(&0), *d.data.get(11).unwrap_or(&0));
    let chance = subs.iter().find(|x| &x.sig == b"RNAM").and_then(|x| x.data.first().copied()).unwrap_or(0);
    Some((flags, chance, start as f32 / 256.0 * 24.0, stop as f32 / 256.0 * 24.0))
}

pub fn cook(lo: &LoadOrder, schema: &Schema, ix: &WorldIndex, interiors: &HashSet<u32>, worlds: &[u32], out: &mut Out) -> String {
    let audio = fnv_world::audio::AudioForms::build(lo, schema);
    // The cooked places' cells.
    let cells: Vec<u32> = ix.cells.values().filter(|c| c.world.is_some_and(|w| worlds.contains(&w)) || (c.world.is_none() && interiors.contains(&c.form_id))).map(|c| c.form_id).collect();
    let (_, markers) = fnv_world::audio::markers(lo, schema, ix, cells.iter().copied());
    let mut data: HashMap<u32, Option<(u32, u8, f32, f32)>> = HashMap::new();
    let mut named: BTreeSet<u32> = BTreeSet::new();
    let mut lines = String::new();
    let mut kept = 0;
    for m in &markers {
        let Some((flags, ..)) = *data.entry(m.sound).or_insert_with(|| sound_data(lo, m.sound)) else { continue };
        if flags & (LOOP | PLAY_AT_RANDOM) == 0 {
            continue;
        }
        let Some(c) = ix.cells.get(&m.cell) else { continue };
        let place = match c.world {
            Some(w) => format!("W{w:08X}"),
            None => format!("I{:08X}", m.cell),
        };
        let [x, y, z] = m.position;
        lines.push_str(&format!("mark {:08X} {place} {x:.0} {y:.0} {z:.0} {:08X} {}\n", m.ref_id, m.sound, u8::from(m.initially_disabled)));
        named.insert(m.sound);
        kept += 1;
    }
    // The background loops: the spaces cells name.
    let mut spaces: BTreeSet<u32> = BTreeSet::new();
    for &cell in &cells {
        let Some(a) = fnv_world::audio::cell_audio(lo, schema, cell).acoustic_space else { continue };
        let Some(c) = ix.cells.get(&cell) else { continue };
        match (c.world, c.grid) {
            (Some(w), Some((gx, gy))) => lines.push_str(&format!("xcell {w:08X} {gx} {gy} {a:08X}\n")),
            (None, _) => lines.push_str(&format!("icell {cell:08X} {a:08X}\n")),
            _ => continue,
        }
        spaces.insert(a);
    }
    let id = |s: Option<u32>| s.map_or("-".to_string(), |s| format!("{s:08X}"));
    for a in &spaces {
        let Some(sp) = audio.spaces.get(a) else { continue };
        named.extend(sp.loops.iter().flatten());
        lines.push_str(&format!("space {a:08X} {} {} {} {}\n", id(sp.loops[0]), id(sp.loops[1]), id(sp.loops[2]), id(sp.loops[3])));
    }
    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut text = String::new();
    let mut cooked = 0;
    for &s in &named {
        if let Some(line) = crate::sound_files(lo, out, s, &mut cache, &listing) {
            text.push_str(&format!("{s:08X} {line}\n"));
            cooked += 1;
        }
        if let Some((flags, chance, start, stop)) = data.entry(s).or_insert_with(|| sound_data(lo, s)).as_ref() {
            text.push_str(&format!("flags {s:08X} {flags} {chance} {start:.2} {stop:.2}\n"));
        }
    }
    text.push_str(&lines);
    let dir = out.dir.join("sound");
    std::fs::create_dir_all(&dir).expect("sound folder");
    std::fs::write(dir.join("ambient.txt"), &text).expect("ambient.txt");
    format!("ambient: {} sound markers in the cooked places, {kept} that loop or play at random; {} acoustic spaces; {} sounds, {cooked} cooked", markers.len(), spaces.len(), named.len())
}
