// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! How fast people and creatures go in their packages and their fights
//! (`Actor::GetWalkSpeed` @fnv 0x00884dc0 and `GetRunSpeed` @fnv 0x00884eb0,
//! fallout/ai/actor.cpp: each actor's own, not one speed for all). The numbers are
//! NVForever's measured ones (engine creature_pace.rs, docs/spec-notes/actors.md §8.10):
//! a creature goes at the root motion of its walk and run clips × its scale × its Speed
//! Mult × its skeleton's share, a person at the people's speeds × Speed Mult × its body
//! armour's share.

use fnv_ai::{ActorSpeeds, Speeds};
use fnv_game::Game;
use fnv_sim::FormId;
use nvv_render::actors::Pace;

/// CREA TNAM to degrees a second, a rate without one, and how far off its way a standing
/// creature may be before it turns on the spot [NVForever creature_pace.rs, observed].
const TNAM_TURN_MULT: f32 = 1.25;
const CREATURE_TURN_RATE: f32 = 300.0;
const CREATURE_SPOT_TURN_START: f32 = 60.0 * std::f32::consts::PI / 180.0;

/// What a creature's skeleton leaves of its clips' pace, walking and running.
fn skeleton_share(skeleton: &str) -> (f32, f32) {
    let path = skeleton.to_ascii_lowercase().replace('/', "\\");
    if path.contains("nvcazadores") {
        (0.70, 0.70)
    } else if path.contains("creatures\\protectron") {
        (0.88, 1.0)
    } else {
        (1.0, 1.0)
    }
}

/// An actor's Speed Mult now, percent (its record's, SetAV, ModAV, effects, damage); 100
/// for a record without one [NVForever creature_pace.rs `current_speed_mult`].
fn speed_mult(g: &mut Game, id: FormId) -> f32 {
    let code = fnv_game::actor_values::SPEED_MULTIPLIER;
    let current = fnv_game::functions::actor_value(g, id, code).ok();
    let set = g.extra.get(&id).is_some_and(|e| e.actor_values.contains_key(&code));
    let empty = if set { None } else { g.base_actor_value(id, code).ok().filter(|r| *r <= 0.0) };
    current.map(|c| c + empty.map_or(0.0, |r| 100.0 - r)).filter(|v| v.is_finite()).map_or(100.0, |v| v.clamp(0.0, 1000.0) as f32)
}

/// The pace of an actor at `mult` percent: a creature's from its clips' own speeds at its
/// scale (`clips`: walk, run) and its skeleton's shares, a person's (`armour`: what its
/// body armour leaves) from the people's.
fn pace(clips: (Option<f32>, Option<f32>), mult: f32, share: (f32, f32), armour: Option<f32>) -> Pace {
    let k = mult / 100.0;
    if let Some(armour) = armour {
        return Pace { walk: fnv_ai::NPC_WALK * k * armour, run: fnv_ai::NPC_RUN * k * armour, fight: k * armour, clip: k, creature: false };
    }
    let clip = |v: Option<f32>| v.filter(|v| *v > 1.0);
    let walk = clip(clips.0).map(|v| v * k * share.0);
    let run = clip(clips.1).map(|v| v * k * share.1).or(walk);
    Pace { walk: walk.unwrap_or(fnv_ai::NPC_WALK * k), run: run.unwrap_or(fnv_ai::NPC_RUN * k), fight: k * share.1, clip: k * share.0, creature: true }
}

/// Actor `id`'s pace now, and how fast it turns (radians a second; `None`: as people do).
/// `clips`: its walk and run clips' own speeds at its scale.
pub fn read(g: &mut Game, id: FormId, skeleton: &str, scale: f32, clips: (Option<f32>, Option<f32>)) -> (Pace, Option<f32>) {
    let mult = speed_mult(g, id);
    let base = fnv_game::functions::base_of(g, id);
    let creature = base.and_then(|b| g.data.actors.get(&b)).is_some_and(|d| &d.sig == b"CREA");
    if !creature {
        let armour = g.armor_speed_mult(id) as f32;
        return (pace(clips, mult, (1.0, 1.0), Some(armour)), None);
    }
    let turn = base
        .and_then(|b| g.creature_turning_speed(b, id))
        .filter(|t| t.is_finite() && *t > 0.0)
        .map_or(CREATURE_TURN_RATE * scale, |t| t * TNAM_TURN_MULT);
    (pace(clips, mult, skeleton_share(skeleton), None), Some(turn.to_radians()))
}

/// What the AI walks it at: `walks_only` when its legs keep it from running.
pub fn speeds(p: Pace, turn: Option<f32>, walks_only: bool) -> ActorSpeeds {
    let s = Speeds { walk: p.walk, run: if walks_only { p.walk } else { p.run } };
    ActorSpeeds { calm: s, alert: s, turn_rate: turn, spot_turn_start: turn.map(|_| CREATURE_SPOT_TURN_START) }
}

/// The least speeds to start walking and to start running (units a second) for one that
/// goes at `walk` and `run`, and those under which it stops doing so: apart, so that a speed
/// near one does not change the clip back and forth. The run begins above the middle
/// (geometric) of the two paces, as NVForever chooses the clip.
pub struct Gaits {
    pub walk: (f32, f32),
    pub run: (f32, f32),
}

pub fn gaits(walk: f32, run: f32) -> Gaits {
    let mid = (walk.max(1.0) * run.max(1.0)).sqrt();
    let run = if run <= walk * 1.05 { (f32::INFINITY, f32::INFINITY) } else { (mid * 1.34, mid) };
    Gaits { walk: ((walk * 0.35).min(30.0), (walk * 0.12).min(10.0)), run }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creatures_go_at_their_clips_pace_and_people_at_theirs() {
        // A dog's run clip (454.75) at 0.8 of its size: 363.8 [observed, actors.md §8.10].
        let dog = pace((Some(100.0 * 0.8), Some(454.75 * 0.8)), 100.0, (1.0, 1.0), None);
        assert!((dog.run - 363.8).abs() < 0.1 && (dog.walk - 80.0).abs() < 0.1);
        // A cazador keeps 0.7 of it; its Speed Mult counts.
        let caz = pace((Some(217.0), Some(546.0)), 250.0, skeleton_share("Creatures\\NVCazadores\\Skeleton.nif"), None);
        assert!((caz.walk - 217.0 * 2.5 * 0.7).abs() < 0.1 && (caz.run - 546.0 * 2.5 * 0.7).abs() < 0.1);
        // Without a run clip it runs at its walk's pace.
        assert_eq!(pace((Some(104.0), None), 100.0, (1.0, 1.0), None).run, 104.0);
        // Heavy armour slows a person's steps, not its clips' rate.
        let man = pace((None, None), 100.0, (1.0, 1.0), Some(0.85));
        assert!((man.run - 344.0 * 0.85).abs() < 0.1 && man.clip == 1.0);
        let legs = speeds(man, None, true);
        assert_eq!(legs.calm.run, legs.calm.walk);
    }

    #[test]
    fn a_slow_walker_still_walks_and_a_fast_one_does_not_run_at_a_walk() {
        // A protectron walks at 22 units a second.
        let slow = gaits(22.0, 83.0);
        assert!(22.0 > slow.walk.0 && slow.walk.1 < slow.walk.0);
        assert!(83.0 > slow.run.0);
        // A cazador's walk (380) is over the people's run.
        let fast = gaits(380.0, 955.0);
        assert!(380.0 < fast.run.1 && 955.0 > fast.run.0);
        // People as before: a run from about 230, kept down to about 170.
        let man = gaits(85.3, 344.0);
        assert!((man.run.0 - 230.0).abs() < 2.0 && (man.run.1 - 171.0).abs() < 2.0 && man.walk == (85.3f32 * 0.35, 10.0));
    }
}
