//! `nvv-actors --ambient`: the world's own sounds (NVForever ambient.rs; docs/spec-notes
//! audio.md §5, §6), cooked into `sound/ambient.txt`:
//!
//! - the sounds, as `script_sounds.txt` has them: `<SOUN> <min> <max> <file,file...>`;
//! - `flags <SOUN> <SNDD flags> <RNAM chance %> <start hour> <stop hour>` [documented:
//!   xEdit SOUN `SNDD`, `RNAM`; the hours as NVForever fx.rs reads them];
//! - `mark <ref> <place> <x> <y> <z> <SOUN> <initially disabled 0/1>`: every reference
//!   whose base is a SOUN that loops or plays at random, in a cooked place (`W<world>` or
//!   `I<cell>`) [NVForever fnv_world::audio::markers];
//! - `once`, as `mark`: one hidden at the start that plays through once when it is shown;
//! - `space <ASPC> <dawn> <afternoon> <dusk> <night>`: the acoustic spaces' background
//!   loops (SOUN or `-`) [NVForever fnv_world::audio::AcousticSpace];
//! - `icell <cell> <ASPC>` and `xcell <world> <x> <y> <ASPC>`: the space of each interior
//!   and exterior cell (CELL `XCAS`);
//! - marks too for the placed objects whose base has a sound of its own ([`OWN_SOUNDS`]:
//!   generators, fires, light boxes);
//! - `creature <ref> <SOUN> <SOUN>`: what a placed creature sounds while it lives and
//!   while it moves (CREA CSDT 11 Conscious Loop, 10 Movement Loop; `-` none) [NVForever
//!   nvforever anim_sounds.rs];
//! - `wwater <world> <SOUN>`, `xwater <world> <x> <y> <SOUN>`, `iwater <cell> <SOUN>`: the
//!   sound of a worldspace's water (WATR `SNAM`), of a cell whose water is another, and of an
//!   interior's; placed waters are marks;
//! - `region <REGN> <SOUN> <weathers> <chance %>`: the regions' sounds (REGN `RDSD`),
//!   `iregs <cell> <REGN>...` and `xregs <world> <x> <y> <REGN>...`: the regions with sounds
//!   of each cell, and `wclass <WTHR> <classification>` [NVForever nvf-play ambient.rs
//!   `region_sounds`].

use crate::Out;
use fnv_esm::{LoadOrder, Schema};
use fnv_world::index::WorldIndex;
use std::collections::{BTreeSet, HashMap, HashSet};

/// SNDD flag bits [documented: xEdit wbDefinitionsFNV.pas SOUN].
pub const PLAY_AT_RANDOM: u32 = 1 << 1;
pub const LOOP: u32 = 1 << 4;

/// The records whose placed references sound a sound of their own, and the subrecord naming
/// it [NVForever nvf-play world_sounds.rs `OWN_SOUNDS`, documented: xEdit].
pub const OWN_SOUNDS: [(&[u8; 4], &[u8; 4]); 9] =
    [(b"ACTI", b"SNAM"), (b"CONT", b"RNAM"), (b"DOOR", b"BNAM"), (b"MSTT", b"SNAM"), (b"STAT", b"RNAM"), (b"LIGH", b"SNAM"), (b"TERM", b"SNAM"), (b"MISC", b"RNAM"), (b"KEYM", b"RNAM")];

/// The sound of its own of a `base`, if any.
fn own_sound(lo: &LoadOrder, base: u32) -> Option<u32> {
    let (pi, rec) = fnv_world::fields::winner(lo, base)?;
    let (_, field) = OWN_SOUNDS.iter().find(|(s, _)| **s == rec.header.sig)?;
    let subs = rec.subrecords().ok()?;
    let local = u32::from_le_bytes(subs.iter().find(|s| &s.sig == *field)?.data.get(..4)?.try_into().ok()?);
    lo.to_global(pi, local).filter(|&g| lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN"))
}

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

pub fn cook(lo: &LoadOrder, schema: &Schema, ix: &WorldIndex, interiors: &HashSet<u32>, worlds: &[u32], resolver: &fnv_actor::Resolver, out: &mut Out) -> String {
    let audio = fnv_world::audio::AudioForms::build(lo, schema);
    // The cooked places' cells.
    let mut cells: Vec<u32> = ix.cells.values().filter(|c| c.world.is_some_and(|w| worlds.contains(&w)) || (c.world.is_none() && interiors.contains(&c.form_id))).map(|c| c.form_id).collect();
    cells.sort_unstable();
    let (_, markers) = fnv_world::audio::markers(lo, schema, ix, cells.iter().copied());
    let mut data: HashMap<u32, Option<(u32, u8, f32, f32)>> = HashMap::new();
    let mut named: BTreeSet<u32> = BTreeSet::new();
    let mut lines = String::new();
    let mut kept = 0;
    for m in &markers {
        let Some((flags, ..)) = *data.entry(m.sound).or_insert_with(|| sound_data(lo, m.sound)) else { continue };
        // One that plays once does so as a script shows it (Vault 11's slide show).
        let once = flags & (LOOP | PLAY_AT_RANDOM) == 0;
        if once && !m.initially_disabled {
            continue;
        }
        let Some(c) = ix.cells.get(&m.cell) else { continue };
        let place = match c.world {
            Some(w) => format!("W{w:08X}"),
            None => format!("I{:08X}", m.cell),
        };
        let [x, y, z] = m.position;
        let kind = if once { "once" } else { "mark" };
        lines.push_str(&format!("{kind} {:08X} {place} {x:.0} {y:.0} {z:.0} {:08X} {}\n", m.ref_id, m.sound, u8::from(m.initially_disabled)));
        named.insert(m.sound);
        kept += 1;
    }
    // A water type's sound (WATR `SNAM`).
    let water_sound = |w: Option<u32>| {
        let (pi, rec) = fnv_world::fields::winner(lo, w?)?;
        let subs = rec.subrecords().ok()?;
        let local = u32::from_le_bytes(subs.iter().find(|s| &s.sig == b"SNAM")?.data.get(..4)?.try_into().ok()?);
        lo.to_global(pi, local).filter(|&g| lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN"))
    };
    // The placed objects' own sounds.
    let mut own: HashMap<u32, Option<u32>> = HashMap::new();
    let mut objects = 0;
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    let in_cells: HashSet<u32> = cells.iter().copied().collect();
    for (r, cell) in refs {
        if !in_cells.contains(&cell) {
            continue;
        }
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(sound) = p.base.and_then(|b| *own.entry(b).or_insert_with(|| own_sound(lo, b).or_else(|| water_sound(fnv_world::sky::placeable_water_type(lo, schema, b))))) else { continue };
        let Some((flags, ..)) = *data.entry(sound).or_insert_with(|| sound_data(lo, sound)) else { continue };
        if flags & (LOOP | PLAY_AT_RANDOM) == 0 || p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        let place = ix.cells.get(&cell).and_then(|c| c.world).map_or_else(|| format!("I{cell:08X}"), |w| format!("W{w:08X}"));
        let [x, y, z] = p.position;
        lines.push_str(&format!("mark {r:08X} {place} {x:.0} {y:.0} {z:.0} {sound:08X} {}\n", u8::from(p.initially_disabled())));
        named.insert(sound);
        objects += 1;
    }
    // The waters' sounds.
    let mut seas: std::collections::BTreeMap<u32, Option<u32>> = Default::default();
    for &cell in &cells {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let own = water_sound(c.water_type);
        match (c.world, c.grid) {
            (Some(w), grid) => {
                let sea = *seas.entry(w).or_insert_with(|| {
                    let s = water_sound(ix.worldspaces.get(&w).and_then(|w| w.water));
                    if let Some(s) = s {
                        lines.push_str(&format!("wwater {w:08X} {s:08X}\n"));
                        named.insert(s);
                    }
                    s
                });
                if let (Some(s), Some((x, y)), true) = (own, grid, own != sea) {
                    lines.push_str(&format!("xwater {w:08X} {x} {y} {s:08X}\n"));
                    named.insert(s);
                }
            }
            (None, _) => {
                if let Some(s) = own {
                    lines.push_str(&format!("iwater {cell:08X} {s:08X}\n"));
                    named.insert(s);
                }
            }
        }
    }
    // The creatures' loops.
    let mut creatures: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"ACRE" && in_cells.contains(&e.cell)).map(|(&r, e)| (r, e.cell)).collect();
    creatures.sort();
    for (r, _) in creatures {
        use fnv_actor::anim_sounds::creature_sound::{CONSCIOUS_LOOP, MOVEMENT_LOOP};
        let Some(base) = fnv_world::placed::placement(lo, schema, r).and_then(|p| p.base) else { continue };
        let Ok(c) = resolver.resolve_creature(fnv_sim::FormId(base), fnv_sim::FormId(r)) else { continue };
        let has = crate::creature_sounds_of(lo, c.creature.0, &[CONSCIOUS_LOOP, MOVEMENT_LOOP]);
        let of = |k: u32| has.iter().find(|s| s.0 == k).map(|s| s.1);
        let (awake, moving) = (of(CONSCIOUS_LOOP), of(MOVEMENT_LOOP));
        if awake.is_none() && moving.is_none() {
            continue;
        }
        named.extend(awake.into_iter().chain(moving));
        let id = |s: Option<u32>| s.map_or("-".to_string(), |s| format!("{s:08X}"));
        lines.push_str(&format!("creature {r:08X} {} {}\n", id(awake), id(moving)));
    }
    // The regions' sounds: the cell's acoustic space's region, then the cell's own.
    let mut regions: BTreeSet<u32> = BTreeSet::new();
    for &cell in &cells {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let space = fnv_world::audio::cell_audio(lo, schema, cell).acoustic_space.and_then(|s| audio.spaces.get(&s)?.region);
        let mut with: Vec<u32> = space.into_iter().chain(fnv_world::audio::cell_regions_merged(lo, schema, cell, ix.merge_region_lists)).filter(|r| audio.region_sounds.contains_key(r)).collect();
        with.dedup();
        if with.is_empty() {
            continue;
        }
        let list: String = with.iter().map(|r| format!(" {r:08X}")).collect();
        match (c.world, c.grid) {
            (Some(w), Some((gx, gy))) => lines.push_str(&format!("xregs {w:08X} {gx} {gy}{list}\n")),
            (None, _) => lines.push_str(&format!("iregs {cell:08X}{list}\n")),
            _ => continue,
        }
        regions.extend(with);
    }
    for r in &regions {
        for s in &audio.region_sounds[r] {
            lines.push_str(&format!("region {r:08X} {:08X} {} {}\n", s.sound, s.weathers, s.chance));
            named.insert(s.sound);
        }
    }
    if !regions.is_empty() {
        let weathers: BTreeSet<u32> = lo.index.keys().copied().filter(|&id| lo.winner(id).is_some_and(|(_, w)| &w.header.sig == b"WTHR")).collect();
        for id in weathers {
            if let Some(w) = fnv_world::sky::weather(lo, schema, id) {
                lines.push_str(&format!("wclass {id:08X} {}\n", w.classification));
            }
        }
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
    format!("ambient: {} sound markers in the cooked places, {kept} that loop or play at random; {objects} objects with a sound of their own; {} regions with sounds; {} acoustic spaces; {} sounds, {cooked} cooked", markers.len(), regions.len(), spaces.len(), named.len())
}
