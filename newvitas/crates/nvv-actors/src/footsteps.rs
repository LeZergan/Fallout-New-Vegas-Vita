//! Footsteps (`--footsteps`), the player's and other people's: the footstep sound records, linked to their ground
//! by name only (`FST<material><kind>`, NVForever audio.md §10.1), cooked into
//! `sound/footsteps.txt`, one line `fst <material> <kind> <file,...> <min> <max>` each (files
//! under `sound/`; how far others' steps are heard), kind `WalkL`, `WalkR`, `RunL`, `RunR`,
//! `Land`, `Jump`; heavy and power armour's own beside the ground's as materials `Armor` and
//! `ArmorPower`, kinds `L` and `R` (ImpactMixer::PlayFootstep @fnv 0x00837cc0). The
//! creatures' (CREA CSDT 0 left foot, 1 right, 2 left back, 3 right back): `feet <set> <kind>
//! <min> <max> <file,...>`, and `crea <base> <set>`.

use crate::{sound_files, Out};
use fnv_esm::LoadOrder;
use std::collections::HashMap;

pub const MATERIALS: [&str; 11] = ["Snow", "Dirt", "Sand", "Grass", "ConcSolid", "ConcBroken", "Wood", "MetalSolid", "MetalSheet", "MetalHollow", "Water"];
/// The kinds; `StairsL`/`StairsR` for stair surfaces (NVForever anim_sounds.rs
/// `footstep_candidates`), a sneaking step's, and those without a side (snow has no others).
pub const KINDS: [&str; 12] = ["SneakL", "SneakR", "Sneak", "Walk", "WalkL", "WalkR", "RunL", "RunR", "Land", "Jump", "StairsL", "StairsR"];

/// Heavy armour's step and power armour's.
const ARMOR: [&str; 2] = ["Armor", "ArmorPower"];

pub fn cook(lo: &LoadOrder, out: &mut Out, listing: &[String]) -> Result<String, String> {
    let mut by_edid: HashMap<String, u32> = HashMap::new();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"SOUN" {
            continue;
        }
        if let Some(e) = r.subrecords().ok().and_then(|s| s.iter().find(|x| &x.sig == b"EDID").map(|x| x.data.split(|&b| b == 0).next().unwrap_or(&[]).to_vec())) {
            let e = String::from_utf8_lossy(&e).to_ascii_lowercase();
            if e.starts_with("fst") {
                by_edid.insert(e, g);
            }
        }
    }
    let mut cache = HashMap::new();
    let mut text = String::new();
    for (m, k) in MATERIALS.iter().flat_map(|m| KINDS.map(|k| (*m, k))).chain(ARMOR.iter().flat_map(|m| [(*m, "L"), (*m, "R")])) {
        {
            let Some(&g) = by_edid.get(&format!("fst{m}{k}").to_ascii_lowercase()) else { continue };
            if let Some(files) = sound_files(lo, out, g, &mut cache, listing) {
                let f: Vec<&str> = files.splitn(3, ' ').collect();
                if let [min, max, files] = f[..] {
                    if !files.is_empty() {
                        text += &format!("fst {m} {k} {files} {min} {max}\n");
                    }
                }
            }
        }
    }
    // The creatures', a set shared by those that sound alike.
    let mut sets: HashMap<String, usize> = HashMap::new();
    let mut bases: Vec<u32> = lo.index.iter().filter_map(|(&g, defs)| defs.last().map(|d| (g, d))).filter(|(_, d)| &lo.records[d.plugin as usize][d.ordinal as usize].header.sig == b"CREA").map(|(g, _)| g).collect();
    bases.sort();
    let mut creatures = String::new();
    for base in bases {
        let mut feet = std::collections::BTreeMap::new();
        for (kind, soun) in crate::creature_sounds_of(lo, base, &[0, 1, 2, 3]) {
            if let Some(files) = sound_files(lo, out, soun, &mut cache, listing) {
                feet.entry(kind).or_insert(files);
            }
        }
        if feet.is_empty() {
            continue;
        }
        let key = feet.iter().map(|(k, f)| format!("{k} {f}")).collect::<Vec<_>>().join("\n");
        let next = sets.len();
        let set = *sets.entry(key).or_insert_with(|| {
            for (k, f) in &feet {
                text += &format!("feet {next} {k} {f}\n");
            }
            next
        });
        creatures += &format!("crea {base:08X} {set}\n");
    }
    text += &creatures;
    if text.is_empty() {
        return Err(format!("no footstep sounds ({} FST records)", by_edid.len()));
    }
    std::fs::create_dir_all(out.dir.join("sound")).map_err(|e| e.to_string())?;
    std::fs::write(out.dir.join("sound").join("footsteps.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}
