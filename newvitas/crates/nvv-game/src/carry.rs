//! Where people carry their weapon: put away on the back or at the hip, drawn when they
//! are alarmed or fight, and put away again after. NVForever `fnv_actor::weapon::WeaponAnim`
//! and docs/spec-notes/actors.md §9: put away, the weapon hangs from its holster clip's
//! bone; the draw clip plays to its end before the weapon can be used, and the weapon
//! changes to the hand at the clip's `Attach` key (back at the put-away's `Detach`).
//!
//! `actors/holsters.txt` (`nvv-actors --holsters`):
//! `holster <rig> <prefix> <bone> <draw clip|-> <s> <attach s> <put-away clip|-> <s> <detach s> <x y z> <qw qx qy qz>`

use std::collections::HashMap;
use std::path::Path;

/// One clip of the cycle: its file, how long it is, and when the weapon changes places.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub clip: Option<String>,
    pub length: f32,
    pub at: f32,
}

/// Where a weapon type hangs on a skeleton while it is put away, and the clips between.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Holster {
    pub bone: String,
    pub draw: Change,
    pub stow: Change,
    pub place: [f32; 3],
    /// w, x, y, z.
    pub turn: [f32; 4],
}

/// By skeleton, then by weapon type (`2hr`).
#[derive(Default)]
pub struct Holsters(pub HashMap<String, HashMap<String, Holster>>);

impl Holsters {
    pub fn load(cooked: &Path) -> Self {
        Self::parse(&nvv_cooked::files::read_to_string(cooked.join("actors").join("holsters.txt")).unwrap_or_default())
    }

    pub fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() != 17 || f[0] != "holster" {
                continue;
            }
            let n: Vec<f32> = [5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16].iter().filter_map(|&k| f[k].parse().ok()).filter(|x: &f32| x.is_finite()).collect();
            if n.len() != 11 {
                continue;
            }
            let clip = |s: &str| (s != "-").then(|| s.to_string());
            all.0.entry(f[1].into()).or_default().insert(f[2].into(), Holster {
                bone: f[3].replace('_', " "),
                draw: Change { clip: clip(f[4]), length: n[0].max(0.0), at: n[1] },
                stow: Change { clip: clip(f[7]), length: n[2].max(0.0), at: n[3] },
                place: [n[4], n[5], n[6]],
                turn: [n[7], n[8], n[9], n[10]],
            });
        }
        all
    }

    pub fn get(&self, rig: &str, prefix: &str) -> Option<&Holster> {
        self.0.get(rig)?.get(prefix)
    }
}

/// Where one weapon is in the cycle, with the time into the clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Carry {
    Away,
    Drawing(f32),
    Out,
    Stowing(f32),
}

impl Carry {
    /// One just come into view: no draw is played for it.
    pub fn at_once(out: bool) -> Self {
        if out { Carry::Out } else { Carry::Away }
    }

    /// The next moment of it. A clip that runs plays to its end before the next change.
    pub fn step(&mut self, want: bool, dt: f32, h: &Holster) {
        *self = match *self {
            Carry::Away if want => Carry::Drawing(0.0),
            Carry::Out if !want => Carry::Stowing(0.0),
            Carry::Drawing(t) if t + dt >= h.draw.length => Carry::Out,
            Carry::Drawing(t) => Carry::Drawing(t + dt),
            Carry::Stowing(t) if t + dt >= h.stow.length => Carry::Away,
            Carry::Stowing(t) => Carry::Stowing(t + dt),
            c => c,
        };
    }

    /// Whether it hangs where it is put away now, and not in the hand.
    pub fn hangs(&self, h: &Holster) -> bool {
        match *self {
            Carry::Away => true,
            Carry::Drawing(t) => t < h.draw.at,
            Carry::Out => false,
            Carry::Stowing(t) => t >= h.stow.at,
        }
    }

    /// The clip it plays between the two, and how far in.
    pub fn clip<'a>(&self, h: &'a Holster) -> Option<(&'a str, f32)> {
        let (c, t) = match *self {
            Carry::Drawing(t) => (&h.draw, t),
            Carry::Stowing(t) => (&h.stow, t),
            _ => return None,
        };
        Some((c.clip.as_deref()?, t.min((c.length - 0.001).max(0.0))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: &str = "holster a.nvb 2hr Bip01_Spine2 d.nvk 0.6 0.3 u.nvk 0.8 0.5 1 2 3 1 0 0 0\nholster a.nvb 1hp Bip01_Pelvis - x 0.3 - 0.8 0.5 1 2 3 1 0 0 0\n";

    #[test]
    fn reads_the_table_and_leaves_out_bad_rows() {
        let h = Holsters::parse(ROW);
        let r = h.get("a.nvb", "2hr").unwrap();
        assert_eq!((r.bone.as_str(), r.draw.clip.as_deref(), r.stow.length, r.place, r.turn[0]), ("Bip01 Spine2", Some("d.nvk"), 0.8, [1.0, 2.0, 3.0], 1.0));
        assert!(h.get("a.nvb", "1hp").is_none() && h.get("b.nvb", "2hr").is_none());
    }

    #[test]
    fn a_draw_and_a_stow_play_out_and_the_weapon_changes_hands_at_its_key() {
        let all = Holsters::parse(ROW);
        let h = all.get("a.nvb", "2hr").unwrap();
        let mut c = Carry::at_once(false);
        assert!(c.hangs(h) && c.clip(h).is_none());
        c.step(true, 0.1, h);
        assert!(c.hangs(h) && c.clip(h) == Some(("d.nvk", 0.0)));
        for _ in 0..4 { c.step(true, 0.1, h); }
        assert!(!c.hangs(h) && matches!(c, Carry::Drawing(_)));
        // The fight ends while it draws: the draw plays out first.
        for _ in 0..3 { c.step(false, 0.1, h); }
        assert!(matches!(c, Carry::Out | Carry::Stowing(_)));
        c.step(false, 0.1, h);
        assert!(!c.hangs(h) && matches!(c, Carry::Stowing(_)));
        for _ in 0..12 { c.step(false, 0.1, h); }
        assert_eq!(c, Carry::Away);
    }
}
