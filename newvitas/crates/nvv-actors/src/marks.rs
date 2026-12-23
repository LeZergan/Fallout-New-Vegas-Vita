//! `actors/marks.txt` (`--marks`): the marks shots and blasts leave on what they strike (IPCT
//! DODT and its texture set, by the impact data set of the weapon or explosion) [NVForever
//! docs/spec-notes/impact-decals.md, `fnv_combat::fx::FxForms::decal`]:
//! - `weapon <WEAP> <set>`, `explosion <EXPL> <set>`: whose impacts they leave;
//! - `mark <set> <material> <texture> <least> <most> <depth> <r> <g> <b>`: a mark's texture (four
//!   in a 2 x 2 grid), its side's range and its depth in units, its colour (0-255).

use crate::Out;
use fnv_combat::fx::{FxForms, IMPACT_MATERIALS};
use std::collections::BTreeSet;

pub fn cook(fx: &FxForms, out: &mut Out) -> String {
    let mut text = String::new();
    let mut sets = BTreeSet::new();
    let mut weapons: Vec<_> = fx.weapons.iter().filter_map(|(id, w)| Some((id.0, w.impact_dataset?.0))).collect();
    weapons.sort();
    let mut explosions: Vec<_> = fx.explosions.iter().filter_map(|(id, x)| Some((id.0, x.impact_dataset?.0))).collect();
    explosions.sort();
    for (kind, list) in [("weapon", &weapons), ("explosion", &explosions)] {
        for (id, set) in list {
            sets.insert(*set);
            text += &format!("{kind} {id:08X} {set:08X}\n");
        }
    }
    for set in sets {
        for mat in IMPACT_MATERIALS {
            let Some((t, d)) = fx.impact(fnv_sim::FormId(set), mat).and_then(|i| fx.decal(i)) else { continue };
            let Some(path) = t.diffuse.as_deref() else { continue };
            let Some(tex) = out.texture(&format!("textures\\{}", path.to_ascii_lowercase().replace('/', "\\"))) else { continue };
            let [r, g, b] = d.color;
            text += &format!("mark {set:08X} {mat} {tex} {} {} {} {r} {g} {b}\n", d.side(0.0), d.side(1.0), d.depth);
        }
    }
    text
}
