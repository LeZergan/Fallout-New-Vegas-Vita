//! The player's footsteps: a footfall every stride walked on the ground, left and right in
//! turn, walking or running by speed; a landing after a fall, a jump's push-off. The sounds
//! are the game's `FST<material><kind>` records (`sound/footsteps.txt`, `nvv-actors
//! --footsteps`).
//!
//! The ground's material: the Havok material of the collision underfoot (the cooked
//! collision's, [`family`]), dirt on the landscape, water when wading; with no material
//! (an older cook), solid concrete off the landscape.

/// Faster than this (units a second) is running [hypothesis: the run speed is 330].
const RUN_ABOVE: f32 = 230.0;
/// Distance between footfalls, walking and running [hypothesis: the first-person run clip
/// puts a footfall every ~0.35 s].
const WALK_STRIDE: f32 = 75.0;
const RUN_STRIDE: f32 = 115.0;
/// Seconds in the air before touching down counts as a landing.
const LAND_AFTER: f32 = 0.35;

#[derive(Default)]
pub struct Footsteps {
    walked: f32,
    left: bool,
    air: f32,
}

impl Footsteps {
    /// One frame: `moved` the horizontal distance walked, `on_ground`, `jumped` this frame,
    /// `speed` units a second. Returns the sound kind due (`WalkL`, `RunR`, `Land`, `Jump`).
    pub fn update(&mut self, moved: f32, on_ground: bool, jumped: bool, speed: f32, dt: f32) -> Option<&'static str> {
        if jumped {
            self.air = 0.0;
            self.walked = 0.0;
            return Some("Jump");
        }
        if !on_ground {
            self.air += dt;
            return None;
        }
        let landed = self.air > LAND_AFTER;
        self.air = 0.0;
        if landed {
            self.walked = 0.0;
            return Some("Land");
        }
        if moved <= 0.0 {
            // Standing: the next step starts a fresh stride.
            self.walked = self.walked.min(WALK_STRIDE * 0.5);
            return None;
        }
        self.walked += moved;
        let run = speed > RUN_ABOVE;
        if self.walked < if run { RUN_STRIDE } else { WALK_STRIDE } {
            return None;
        }
        self.walked = 0.0;
        self.left = !self.left;
        Some(match (run, self.left) {
            (true, true) => "RunL",
            (true, false) => "RunR",
            (false, true) => "WalkL",
            (false, false) => "WalkR",
        })
    }
}

/// The ground's material for the footstep sounds when the collision gives none.
pub fn material(interior: bool, on_landscape: bool) -> &'static str {
    if !interior && on_landscape {
        "Dirt"
    } else {
        "ConcSolid"
    }
}

/// The footstep family (`FST<family>...`) of a Havok material code and whether it is
/// stairs (codes 64-127), as NVForever fnv-actor anim_sounds.rs `footstep_family`.
pub fn family(code: u8) -> (&'static str, bool) {
    let stairs = matches!(code / 32, 2 | 3);
    let family = match code % 32 {
        // Stone, glass, heavy stone, bottles.
        0 | 3 | 10 | 24 => "ConcSolid",
        19 => "ConcBroken",
        2 | 1 | 6 | 7 | 31 => "Dirt",
        4 => "Grass",
        8 => "Water",
        9 | 12 => "Wood",
        // Snow has no cooked footfalls here: dirt's.
        14 => "Dirt",
        18 => "Sand",
        // Hollow metal, vehicle bodies and hollow parts, barrels, shopping carts.
        16 | 20 | 22 | 23 | 28 => "MetalHollow",
        // Sheet metal, cans, lunchboxes.
        17 | 25 | 29 => "MetalSheet",
        // Metal, heavy metal, chain, elevators, solid vehicle parts, guns, the rest.
        _ => "MetalSolid",
    };
    (family, stairs)
}

/// The kinds to try for a footfall, best first: on stairs a walk or run step takes the
/// family's stairs sound of its side (NVForever `footstep_candidates`).
pub fn kinds(kind: &'static str, stairs: bool) -> Vec<&'static str> {
    let side = match kind {
        "WalkL" | "RunL" => Some("StairsL"),
        "WalkR" | "RunR" => Some("StairsR"),
        _ => None,
    };
    let mut v = Vec::new();
    if let Some(s) = side.filter(|_| stairs) {
        v.push(s);
    }
    v.push(kind);
    if kind.starts_with("Run") {
        v.push(if kind.ends_with('L') { "WalkL" } else { "WalkR" });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_alternates_feet_every_stride() {
        let mut f = Footsteps::default();
        let mut got = Vec::new();
        for _ in 0..30 {
            // 330 units a second at 30 frames: 11 units a frame, a step every ~10 frames.
            if let Some(k) = f.update(11.0, true, false, 330.0, 1.0 / 30.0) {
                got.push(k);
            }
        }
        assert_eq!(got, vec!["RunL", "RunR"]);
    }

    #[test]
    fn a_fall_lands_and_a_hop_does_not() {
        let mut f = Footsteps::default();
        assert_eq!(f.update(0.0, true, true, 0.0, 0.03), Some("Jump"));
        for _ in 0..5 {
            assert_eq!(f.update(0.0, false, false, 0.0, 0.03), None);
        }
        assert_eq!(f.update(0.0, true, false, 0.0, 0.03), None, "0.15 s up: no landing");
        for _ in 0..20 {
            f.update(0.0, false, false, 0.0, 0.03);
        }
        assert_eq!(f.update(0.0, true, false, 0.0, 0.03), Some("Land"));
    }

    #[test]
    fn havok_materials_pick_their_family_and_stairs() {
        assert_eq!(family(9), ("Wood", false));
        assert_eq!(family(9 + 64), ("Wood", true));
        assert_eq!(family(16), ("MetalHollow", false));
        assert_eq!(family(0), ("ConcSolid", false));
        assert_eq!(kinds("RunL", true), vec!["StairsL", "RunL", "WalkL"]);
        assert_eq!(kinds("Land", true), vec!["Land"]);
    }

    #[test]
    fn materials() {
        assert_eq!(material(false, true), "Dirt");
        assert_eq!(material(false, false), "ConcSolid");
        assert_eq!(material(true, false), "ConcSolid");
    }
}
