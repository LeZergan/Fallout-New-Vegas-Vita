//! Hostile people and robots with a gun (`crate::arms`) keep their distance and shoot: they
//! come along the navmesh until the player is in range and in sight, stand, turn and fire
//! at the gun's rate (slowed for aim [hypothesis]), each shot hitting by
//! `arms::hit_chance`.
//!
//! A first fight: the player shoots straight from the crosshair (R), hostile creatures chase
//! and bite. Hostility, health and bite damage come from the records (`nvv_cooked::actors`:
//! AIDT aggression, CREA DATA health and damage); a creature whose aggression is at least
//! Aggressive attacks the player on sight [hypothesis: the game also weighs factions and the
//! aggro radius warning, NVForever `fnv-game::aggro`]. Creatures chase along the cooked
//! navmesh (`crate::nav`: a path to the player every half second, walking its waypoints at
//! the navmesh's height, interiors' floors included); where there is no path (the navmesh
//! not in yet, the player off it) they run straight at the player over the landscape.

use glam::{Vec2, Vec3};
use nvv_cooked::interiors::Place;
use crate::arms::{Arms, Attack, TimedAttack};
use crate::body_spacing::{self, Body};
use crate::creature_attacks::{Catalogue, NaturalAttack, Swing};
use crate::nav::NavWorld;
use crate::tactics::{self, Fighter, Now, Order, Side, Striker};
use nvv_render::actors::{ActorSet, ActorState, Clip};
use std::collections::HashMap;

/// A chasing creature's way to the player and the time to the next path.
#[derive(Default)]
struct Chase {
    way: Vec<Vec3>,
    repath: f32,
    /// The place its tactics sent it to (None: after its target), and whether no way
    /// led there.
    to: Option<Vec3>,
    failed: bool,
    /// Seconds no way has led to where its target stands (up on a rock, behind a fence).
    out: f32,
    kept_out: bool,
    // A blocked pursuit still owns movement while the body stands idle.
    blocked: bool,
}

/// Whether the way from `from` ends where one who strikes `reach` far does not reach a target
/// at `feet` (up on a rock, behind a fence). Not known off the mesh: no.
fn out_of_reach(nav: &NavWorld, from: Vec3, feet: Vec3, reach: f32, way: Option<&[Vec3]>) -> bool {
    let Some(end) = way.and_then(|w| w.last()) else { return nav.height_at(from).is_some() && nav.footing(feet, reach).is_none() };
    let ground = nav.height_at(*end).unwrap_or(end.z);
    end.truncate().distance(feet.truncate()) > reach || (ground - feet.z).abs() > STRIKE_HEIGHT
}

/// Follow the donor actor_physics.rs movement invariant: resolve static
/// collision even when no other actor clipped this step. This fork uses
/// the cooked collision mesh rather than the donor Rapier controller.
pub fn walk_clear(from: Vec3, to: Vec3, height: f32, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) -> bool {
    if from.truncate() == to.truncate() {
        return true;
    }
    let chest = Vec3::Z * (height * 0.45).clamp(18.0, 48.0);
    solid_clear(from + chest, to + chest)
}

/// How long, in seconds, something solid keeps one who walks by the game's own paths.
const KEPT_MOST: f32 = 1.5;

/// Where one comes to stand whose path leads from `old` to `new`: there; beside it where something
/// solid lies between, along that; nowhere new for want of both. `kept`: the seconds it was in the way
/// so far. The paths lead over the walkable mesh, which knows nothing of a sheet of metal leaning on
/// it, and one put down inside a thing stood there for good, walking on the spot (Trudy on her way home,
/// device run check6, 2026-12-28): after [`KEPT_MOST`] it goes on all the same.
pub fn walk_past(old: Vec3, new: Vec3, height: f32, kept: &mut f32, dt: f32, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Option<Vec3> {
    if walk_clear(old, new, height, solid_clear) {
        *kept = (*kept - dt * 0.5).max(0.0);
        return Some(new);
    }
    *kept = (*kept + dt).min(KEPT_MOST + 0.5);
    if *kept >= KEPT_MOST {
        return Some(new);
    }
    let step = (new - old).truncate();
    [0.6f32, -0.6, 1.2, -1.2].into_iter().find_map(|turn| {
        let to = old + (Vec2::from_angle(turn).rotate(step) * 0.9).extend(new.z - old.z);
        walk_clear(old, to, height, solid_clear).then_some(to)
    })
}

#[cfg(test)]
mod walk_tests {
    use super::*;

    #[test]
    fn a_walker_slides_along_what_is_in_its_way_and_is_not_kept_for_good() {
        // A sheet of metal across x = 10, from y = -50 to 50.
        let mut wall = |a: Vec3, b: Vec3| {
            let k = (10.0 - a.x) / (b.x - a.x);
            !((a.x < 10.0) != (b.x < 10.0) && (a.y + (b.y - a.y) * k).abs() < 50.0)
        };
        let goal = Vec3::new(200.0, 30.0, 0.0);
        let (mut at, mut kept, mut t) = (Vec3::new(-60.0, 0.0, 0.0), 0.0, 0.0);
        while at.x < 100.0 && t < 20.0 {
            let to = at + (goal - at).normalize() * 85.0 / 30.0;
            at = walk_past(at, to, 120.0, &mut kept, 1.0 / 30.0, &mut wall).unwrap_or(at);
            t += 1.0 / 30.0;
        }
        assert!(t < 6.0, "{t}");
        // Shut in all round: kept, then let go.
        let mut kept = 0.0;
        let step = |kept: &mut f32| walk_past(Vec3::ZERO, Vec3::X, 120.0, kept, 0.1, &mut |_, _| false);
        assert!((0..14).all(|_| step(&mut kept).is_none()));
        assert_eq!((0..3).filter_map(|_| step(&mut kept)).last(), Some(Vec3::X));
        // Clear ground is walked as ever.
        assert_eq!(walk_past(Vec3::ZERO, Vec3::X, 120.0, &mut kept, 0.1, &mut |_, _| true), Some(Vec3::X));
    }
}

/// The most a step on the walkable mesh rises or falls.
const STEP_RISE: f32 = 36.0;
/// How steep a bank an actor walks up away from the mesh: the original's 56 degrees
/// [NVForever fnv-phys character.rs `ACTOR_MAX_SLOPE_DEG`].
const BANK_RISE: f32 = 1.483;

/// Where an actor `height` high and `radius` thick comes to stand that steps from `from` by
/// `step`: on the mesh, or on the land as steep as actors walk; none where a wall or a height
/// is in the way. (Off the mesh only its middle was tried, and any height taken: enemies stood
/// half in walls and went up sheer rock.)
fn footing_of(from: Vec3, radius: f32, height: f32, step: Vec2, nav: Option<&NavWorld>, ground: &dyn Fn(Vec3) -> Option<f32>, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Option<Vec3> {
    let mut to = from + step.extend(0.0);
    let probe = Vec3::Z * 40.0;
    if let Some(z) = nav.and_then(|n| n.height_at(to + probe)) {
        // From the floor it stands on: one put down wrong finds its floor again.
        let floor = nav.and_then(|n| n.height_at(from + probe)).unwrap_or(from.z);
        to.z = z;
        return ((z - floor).abs() <= STEP_RISE && walk_clear(from, to, height, solid_clear)).then_some(to);
    }
    to.z = ground(to).unwrap_or(from.z);
    let floor = ground(from).unwrap_or(from.z);
    if to.z - floor > step.length() * BANK_RISE + 1.0 {
        return None;
    }
    // No mesh keeps its sides out of the walls here: its front is tried as well.
    let front = to + (step.normalize_or_zero() * radius).extend(0.0);
    walk_clear(from, front, height, solid_clear).then_some(to)
}

/// A sidestep may not cross solid geometry or leave the actor's walkable floor.
fn adjusted_footing(body: Body, step: Vec2, nav: Option<&NavWorld>, ground: &dyn Fn(Vec3) -> Option<f32>, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Option<Vec3> {
    if step.length_squared() < 1e-6 {
        return None;
    }
    if let Some(n) = nav.filter(|n| n.tri_at(body.feet + Vec3::Z * 40.0).is_some()) {
        n.height_at(body.feet + step.extend(40.0))?;
    }
    footing_of(body.feet, body.radius, body.height, step, nav, ground, solid_clear)
}

/// The turn rate (radians a second) from which a standing person plays its turn clip.
const TURN_SHOWN: f32 = 0.6;

/// Pitch the up and down aim clips stand for.
const AIM_PITCH_FULL: f32 = 1.0;

/// Lays `tilt` (an aim clip, its time, its weight) over actor `i`'s pose, or takes the one
/// laid before off; an idle the game plays on that layer (`gameidles`) is left alone.
fn set_tilt(layer: &mut HashMap<usize, (String, f32, f32)>, tilted: &mut HashMap<usize, String>, i: usize, tilt: Option<(&str, f32, f32)>) {
    let free = layer.get(&i).is_none_or(|(c, ..)| tilted.get(&i) == Some(c));
    if !free {
        tilted.remove(&i);
        return;
    }
    match tilt {
        Some((c, t, w)) => {
            layer.insert(i, (c.to_string(), t, w));
            tilted.insert(i, c.to_string());
        }
        None => {
            if tilted.remove(&i).is_some() {
                layer.remove(&i);
            }
        }
    }
}

/// The body part a shot along `d` from `eye` strikes on an actor posed at `at` (its bones'
/// world positions; `parents`, `names` its skeleton), of size `size` (its largest side):
/// the part whose capsule chain the line passes nearest within the chain's radius, by
/// share of that radius. As NVForever's hit volumes (nvf-play hitvol.rs, `limb_radius`;
/// nvforever limbs.rs `part_chains`): a part is its own bones, from its node to the
/// farthest of them, the one leading to another part when there is one (the torso's spine
/// toward the neck); a capsule's radius is a share of the actor's size by kind of limb.
pub fn part_struck(parents: &[Option<usize>], names: &[String], at: &[Vec3], parts: &[crate::vats::Part], size: f32, eye: Vec3, d: Vec3) -> Option<usize> {
    let chains = part_chains(parents, names, at, parts);
    let mut best: Option<(f32, usize)> = None;
    for (k, chain) in chains.iter().enumerate() {
        let r = limb_share(parents, names, parts, k) * size;
        let r = r.max(2.0);
        let pts: Vec<Vec3> = chain.iter().map(|&b| at[b]).collect();
        let segs: Vec<(Vec3, Vec3)> = if pts.len() == 1 { vec![(pts[0], pts[0])] } else { pts.windows(2).map(|w| (w[0], w[1])).collect() };
        for (a, b) in segs {
            let (off, along) = ray_segment(eye, d, a, b);
            if along > 0.0 && off < r && best.is_none_or(|x| off / r < x.0) {
                best = Some((off / r, k));
            }
        }
    }
    best.map(|b| b.1)
}

/// The share of an actor's size its part `k`'s capsules have as radius (NVForever nvf-play
/// hitvol.rs `limb_radius` [design there]): head 0.065, torso 0.10, arm 0.042, leg 0.058,
/// else 0.05. The torso is the part other parts hang from; arms and legs by their bones.
fn limb_share(parents: &[Option<usize>], names: &[String], parts: &[crate::vats::Part], k: usize) -> f32 {
    let p = &parts[k];
    if p.head {
        return 0.065;
    }
    let holds_another = parts.iter().enumerate().any(|(j, o)| j != k && is_ancestor(parents, p.bone, o.bone));
    if holds_another {
        return 0.10;
    }
    let n = names.get(p.bone).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    if ["thigh", "calf", "leg", "foot"].iter().any(|w| n.contains(w)) {
        0.058
    } else if ["arm", "clavicle", "hand", "forearm"].iter().any(|w| n.contains(w)) {
        0.042
    } else {
        0.05
    }
}

fn is_ancestor(parents: &[Option<usize>], a: usize, mut b: usize) -> bool {
    while let Some(p) = parents.get(b).copied().flatten() {
        if p == a {
            return true;
        }
        b = p;
    }
    false
}

/// Each part's chain of bones (NVForever nvforever limbs.rs `part_chains`): from the part's
/// node along its own bones (its subtree without other parts' subtrees) to the farthest
/// of them, among those that lead on to another part when there are such; not from the
/// root or the accumulation node, which stand at the feet.
fn part_chains(parents: &[Option<usize>], names: &[String], at: &[Vec3], parts: &[crate::vats::Part]) -> Vec<Vec<usize>> {
    let nodes: Vec<usize> = parts.iter().map(|p| p.bone).collect();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); parents.len()];
    for (i, p) in parents.iter().enumerate() {
        if let Some(p) = p.filter(|&p| p < parents.len()) {
            children[p].push(i);
        }
    }
    let is_bone = |i: usize| names[i].to_ascii_lowercase().starts_with("bip01");
    nodes
        .iter()
        .map(|&n| {
            if n >= parents.len() {
                return Vec::new();
            }
            let mut own = Vec::new();
            let mut stack = vec![n];
            while let Some(i) = stack.pop() {
                own.push(i);
                stack.extend(children[i].iter().copied().filter(|c| !nodes.contains(c)));
            }
            let others: Vec<usize> = nodes.iter().copied().filter(|&o| o != n && o < parents.len() && is_ancestor(parents, n, o)).collect();
            let connecting: Vec<usize> = own.iter().copied().filter(|&i| i != n && others.iter().any(|&o| is_ancestor(parents, i, o))).collect();
            let candidates: Vec<usize> = if connecting.is_empty() { own.iter().copied().filter(|&i| i != n && is_bone(i)).collect() } else { connecting };
            let end = candidates.into_iter().max_by(|&a, &b| at[a].distance(at[n]).total_cmp(&at[b].distance(at[n])));
            let mut path = Vec::new();
            if let Some(mut i) = end {
                while i != n {
                    path.push(i);
                    match parents[i] {
                        Some(p) => i = p,
                        None => break,
                    }
                }
            }
            path.push(n);
            path.reverse();
            let root_like = |i: usize| parents[i].is_none_or(|p| parents[p].is_none()) || names[i].to_ascii_lowercase().contains("nonaccum");
            while path.len() > 1 && root_like(path[0]) {
                path.remove(0);
            }
            path
        })
        .collect()
}

/// The least distance between the line from `eye` along unit `d` and the segment `a`-`b`,
/// and how far along the line that is.
fn ray_segment(eye: Vec3, d: Vec3, a: Vec3, b: Vec3) -> (f32, f32) {
    let ab = b - a;
    let len2 = ab.length_squared();
    // Sample the segment's nearest point by the closed form of two lines, clamped.
    let w = a - eye;
    let (bd, wd) = (ab.dot(d), w.dot(d));
    let s = if len2 < 1e-6 {
        0.0
    } else {
        let denom = len2 - bd * bd;
        if denom.abs() < 1e-6 { 0.0 } else { ((bd * wd - ab.dot(w)) / denom).clamp(0.0, 1.0) }
    };
    let p = a + ab * s;
    let t = (p - eye).dot(d);
    ((p - (eye + d * t)).length(), t)
}

/// The player's body for traced shots: a standing cylinder this high and wide (a person's
/// BBX half depth, 17.6) [design: the body's shape kept simple].
const BODY_HEIGHT: f32 = 125.0;
const BODY_RADIUS: f32 = 17.6;

/// Bands of the player's standing body by which a shot's point picks the part it strikes:
/// above this share of the height the head, below this the legs, and further to a side
/// than this share of the radius an arm (NVForever nvf-play combat.rs
/// `player_hit_condition` [hypothesis there: the original's choice was not measured]).
const PLAYER_HEAD_HEIGHT: f32 = 0.86;
const PLAYER_LEG_HEIGHT: f32 = 0.50;
const PLAYER_ARM_RADIUS: f32 = 0.60;

/// The limb condition of the part a shot at `point` strikes on the player standing at
/// `feet`, facing `yaw` (radians from +x, counter-clockwise, as the view), on the traced-shot
/// body above.
pub fn player_hit_condition(point: Vec3, feet: Vec3, yaw: f32) -> u16 {
    // The limb conditions (actor values 25-30: Perception, Endurance, Left/Right Attack,
    // Left/Right Mobility Condition) [documented: GECK wiki Actor Value list].
    const HEAD: u16 = 25;
    const TORSO: u16 = 26;
    const LEFT_ARM: u16 = 27;
    const RIGHT_ARM: u16 = 28;
    const LEFT_MOBILITY: u16 = 29;
    const RIGHT_MOBILITY: u16 = 30;
    let z = (point[2] - feet[2]).clamp(0.0, BODY_HEIGHT) / BODY_HEIGHT;
    // Along the body's right: (sin yaw, -cos yaw).
    let side = (point[0] - feet[0]) * yaw.sin() - (point[1] - feet[1]) * yaw.cos();
    if z > PLAYER_HEAD_HEIGHT {
        HEAD
    } else if z < PLAYER_LEG_HEIGHT {
        if side < 0.0 { LEFT_MOBILITY } else { RIGHT_MOBILITY }
    } else if side.abs() > BODY_RADIUS * PLAYER_ARM_RADIUS {
        if side < 0.0 { LEFT_ARM } else { RIGHT_ARM }
    } else {
        TORSO
    }
}

// fallout/ai/combat/combatprocedureattackranged.cpp GetTargetedPoint @fnv 0x009d1c90,
// AimAtTarget @fnv 0x009d1de0 and Update @fnv 0x009d0a30 use a target point and
// check the projectile path. Approximate a loaded rival by its scaled model dimensions.
// Keep the player's existing cylinder and aim fraction, including for suppression.
#[derive(Clone, Copy)]
pub struct ShotBody {
    feet: Vec3,
    radius: f32,
    height: f32,
}

impl ShotBody {
    /// Use a rival’s scaled radius and height, or the player cylinder for None.
    pub fn new(feet: Vec3, size: Option<(f32, f32)>) -> Self {
        let (radius, height) = size.unwrap_or((BODY_RADIUS, BODY_HEIGHT));
        Self { feet, radius, height }
    }

    fn aim(self) -> Vec3 {
        self.feet + Vec3::Z * (self.height * 0.6)
    }
}

// fnv_combat::spread::spread_dir requires two [0,1) samples. Split
// one draw evenly so we retain the combat RNG sequence. A 12-bit angle
// divided by 10009 previously left both lower quadrants unreachable.
// Cf. fallout/ai/combat/projectile.cpp ContinuousBeamProjectile::UpdateProjectile
// @fnv 0x009ab390 for full-circle azimuth. Keep the existing NPC cone law.
fn spread_sample(word: u32) -> (f32, f32) {
    ((word & 0xffff) as f32 / 65536.0, (word >> 16) as f32 / 65536.0)
}

/// Whether a shot from `muzzle` aimed at the chest of a body standing at `feet`, sent
/// within a cone of `cone_deg` (half-angle) by the uniform numbers `u1`, `u2`, passes
/// through that body.
#[cfg(test)]
fn shot_hits(muzzle: Vec3, feet: Vec3, cone_deg: f32, u1: f32, u2: f32) -> bool {
    shot_point(muzzle, ShotBody::new(feet, None), cone_deg, u1, u2, &mut |_, _| true).is_some()
}

/// Where such a shot passes through the body (on its axis, for the part it strikes), or
/// None when it misses.
pub fn shot_point(muzzle: Vec3, body: ShotBody, cone_deg: f32, u1: f32, u2: f32, sight: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Option<Vec3> {
    let feet = body.feet;
    let chest = body.aim();
    let aim = chest - muzzle;
    if aim.length_squared() < 1.0 {
        return sight(muzzle, chest).then_some(chest);
    }
    let d = Vec3::from(fnv_combat::spread::spread_dir(aim.normalize().to_array(), cone_deg.max(0.0), u1, u2));
    // Where the line comes nearest the body's axis, horizontally.
    let (o, dh) = ((muzzle - feet).truncate(), d.truncate());
    let t = if dh.length_squared() < 1e-6 { aim.length() } else { (-o.dot(dh) / dh.length_squared()).max(0.0) };
    let p = muzzle + d * t;
    // A clear centre line does not guarantee that the spread ray clears cover.
    ((p - feet).truncate().length_squared() <= body.radius * body.radius
        && (feet.z..=feet.z + body.height).contains(&p.z)
        && sight(muzzle, p)).then_some(p)
}

fn walk_around(state: &mut ActorState, creature: Option<f32>, way: Vec2, dt: f32, speed: f32, slot: usize, bodies: &mut [Option<Body>], nav: Option<&NavWorld>, ground: &dyn Fn(Vec3) -> Option<f32>, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) -> f32 {
    let from = state.pos;
    // An animal goes where its body points and slows down while it comes round: at full
    // speed any way it slid sideways through a third of its run after a player walking round
    // it, and one behind another of its pack went to and fro each frame.
    let pace = creature.map_or(1.0, |_| heading_off(state.rot_z, way).cos().clamp(TURNING_PACE, 1.0));
    let step = way.normalize_or_zero() * (speed * pace * dt).min(way.length());
    let body = bodies[slot];
    let clipped = body.map_or(step, |body| body_spacing::clip(body, step, bodies));
    let to = if let Some(body) = body.filter(|_| (clipped - step).length_squared() > 1e-5) {
        let mut to = adjusted_footing(body, clipped, nav, ground, solid_clear);
        if clipped.length_squared() < step.length_squared() * 0.5 {
            // Follow the edge of an actor blocking the centre line. Prefer the same
            // side on successive frames, and try the other when there's a wall.
            let side = if body.id & 1 == 0 { step.perp() } else { -step.perp() };
            for turn in [side, -side] {
                let detour = body_spacing::clip(body, step * 0.45 + turn * 0.89, bodies);
                if detour.length_squared() <= clipped.length_squared() {
                    continue;
                }
                if let Some(pos) = adjusted_footing(body, detour, nav, ground, solid_clear) {
                    to = Some(pos);
                    break;
                }
            }
        }
        to.unwrap_or(from)
    } else {
        let (radius, height) = body.map_or((20.0, 128.0), |b| (b.radius, b.height));
        let mut to = footing_of(from, radius, height, step, nav, ground, solid_clear);
        if to.is_none() && step.length_squared() > 1e-6 && walk_clear(from, from + step.extend(0.0), height, solid_clear) {
            // Its middle could go on and its side may not: along what is there (a character
            // controller slides). Straight against a wall it stands.
            for turn in [0.7f32, -0.7, 1.3, -1.3] {
                let along = Vec2::from_angle(turn).rotate(step) * turn.cos();
                to = footing_of(from, radius, height, along, nav, ground, solid_clear);
                if to.is_some() {
                    break;
                }
            }
        }
        to.unwrap_or(from)
    };
    let moved = (to - from).truncate();
    let aside = creature.is_some() && moved.length_squared() > 0.01 && heading_off(state.rot_z, moved).abs() > GOES_AHEAD;
    let to = if aside { from + (to - from) * (TURNING_PACE / pace).min(1.0) } else { to };
    state.pos = to;
    if let Some(body) = &mut bodies[slot] {
        body.feet = to;
    }
    if moved.length_squared() > 0.01 {
        turn_to(state, moved, creature, dt);
    }
    let moved = (to - from).truncate();
    moved.length()
}

/// The step an attacker makes after its target while it swings: straight at it, up to its
/// body and never around it, facing on as its turn has it. (`walk_around` went round the
/// target's own body as round a bystander's: a gecko circled the player, its back half
/// turned, with every bite.)
fn lunge(state: &mut ActorState, way: Vec2, dt: f32, speed: f32, slot: usize, bodies: &mut [Option<Body>], nav: Option<&NavWorld>, ground: &dyn Fn(Vec3) -> Option<f32>, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) {
    let ahead = way.normalize_or_zero();
    let step = ahead * (speed * dt).min(way.length());
    let Some(body) = bodies[slot] else { return };
    let step = ahead * body_spacing::clip(body, step, bodies).dot(ahead).max(0.0);
    if step.length_squared() < 1e-6 {
        return;
    }
    if let Some(to) = adjusted_footing(body, step, nav, ground, solid_clear) {
        state.pos = to;
        bodies[slot] = Some(Body { feet: to, ..body });
    }
}

// fallout/ai/actor.cpp Actor::UpdateAnimationMovement @fnv 0x008885e0
// advances idle time when stationary. Use the port's resolved horizontal
// step to choose the clip, including detours. A paused frame changes neither.
fn gait_time(s: &mut ActorState, gait: Clip, moved: f32, speed: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    let clip = if moved > 0.0 { gait } else { Clip::Idle };
    if s.clip != clip {
        s.clip = clip;
        s.anim_t = 0.0;
    }
    if moved > 0.0 { (moved / speed).min(dt) } else { dt }
}

/// The world as a gunman's tactics see it.
struct Ground<'a> {
    nav: &'a NavWorld,
    sight: &'a mut dyn FnMut(Vec3, Vec3) -> bool,
}

impl tactics::Field for Ground<'_> {
    fn footing(&mut self, at: Vec3, within: f32) -> Option<Vec3> {
        self.nav.footing(at + Vec3::Z * 20.0, within)
    }
    fn sight(&mut self, from: Vec3, to: Vec3) -> bool {
        (self.sight)(from, to)
    }
    fn cover(&mut self, at: Vec3, radius: f32) -> Vec<Side> {
        self.nav.cover_edges(at, radius)
    }
}

struct WeaponAttack {
    weapon: u32,
    elapsed: f32,
    /// A power attack (`Arms::power`).
    power: bool,
}

impl WeaponAttack {
    fn step(&mut self, dt: f32, attack: TimedAttack) -> bool {
        let before = self.elapsed;
        self.elapsed += dt;
        before < attack.contact && self.elapsed >= attack.contact
    }
}

/// A waypoint counts as reached this near (horizontally).
const REACHED: f32 = 30.0;
/// The least share of its speed an animal keeps while it turns to its way.
const TURNING_PACE: f32 = 0.1;
/// How far off its body's heading (radians) it goes at its pace.
const GOES_AHEAD: f32 = 0.6;
/// Seconds without a way to its target until one who fights up close gives up going there
/// (CombatProcedureAttackMelee::Update, combatprocedureattackmelee.cpp: 2.0 s of failed
/// paths, then CombatState::SetLocationUnreachable @fnv 0x009cc490), how far off it then
/// watches it from [design; the original has it avoid the threat], and from how far.
const NO_WAY: f32 = 2.0;
const WATCH_FROM: f32 = 800.0;
const WATCH_WITHIN: f32 = 1500.0;
/// How much higher or lower than itself the tallest strikes at (the swing's own limit).
const STRIKE_HEIGHT: f32 = 76.0;
/// A gunman stands and fires within this part of its gun's range (and 1,500 units).
const STAND_OFF: f32 = 0.85;
/// Only for a gun whose record the game's rules have not given (`NpcGun::paced`): its
/// time between shots is its gun's times this, plus [`AIM_TIME`] [hypothesis]. A paced gun
/// fires as NVForever's NPCs do: bursts, or the Semi-Automatic Fire Delay after each shot.
const FIRE_SLOWER: f32 = 2.5;
const AIM_TIME: f32 = 0.3;
/// Seconds before a gunman's first shot, after it has the player in sight [hypothesis: it
/// draws its weapon and aims].
const DRAW_TIME: f32 = 1.2;
/// How long a gunman's attack clip shows after a shot, seconds [design].
const ATTACK_SHOWN: f32 = 0.45;
/// Eye height of a gunman, for its line of sight.
const GUNMAN_EYE: f32 = 110.0;

/// How far the player's shots reach [hypothesis: the weapon's own range is the AI's].
const SHOT_RANGE: f32 = 6000.0;
/// Creatures notice the player within this (or their aggro radius, if larger).
const NOTICE: f32 = 1500.0;
/// The share of the noticing distance left while the player sneaks [hypothesis: stands in
/// for the game's detection, which weighs light, movement and Sneak skill].
pub const SNEAK_NOTICE: f32 = 0.4;
/// A sneak attack's damage multiplier [hypothesis: the game makes it a critical, whose
/// damage the weapon's critical damage and multiplier set].
pub const SNEAK_ATTACK: f32 = 2.0;
/// They stop chasing past this.
const GIVE_UP: f32 = 4000.0;
const CREATURE_SPEED: f32 = 300.0;
/// Combat turn rates, radians a second (NVForever fnv_ai::alert COMBAT_TURN_NEAR and
/// COMBAT_TURN_WIDE, observed on the original; COMBAT_TURN_CREATURE × a creature's own
/// rate: its record's turning speed, Actor::GetTurningSpeed @fnv 0x008d47f0,
/// fallout/ai/actor.cpp).
const COMBAT_TURN_NEAR: f32 = 225.0 * std::f32::consts::PI / 180.0;
const COMBAT_TURN_WIDE: f32 = 275.0 * std::f32::consts::PI / 180.0;
const COMBAT_TURN_CREATURE: f32 = 2.0;
/// A creature's own rate until its record has been read.
const CREATURE_TURN: f32 = 240.0 * std::f32::consts::PI / 180.0;
/// The combat turn rate with `off` radians still to turn.
fn combat_turn_rate(off: f32, creature: Option<f32>) -> f32 {
    if let Some(own) = creature {
        COMBAT_TURN_CREATURE * own
    } else if off.abs() <= std::f32::consts::FRAC_PI_2 {
        COMBAT_TURN_NEAR
    } else {
        COMBAT_TURN_WIDE
    }
}

/// From heading `from` to the way `to` lies, the shorter way round (radians).
pub fn heading_off(from: f32, to: Vec2) -> f32 {
    use std::f32::consts::{PI, TAU};
    (to.x.atan2(to.y) - from + PI).rem_euclid(TAU) - PI
}

/// Turns a fighter towards `to` at the combat turn rate, however it moves: walking round a
/// corner, starting a blow or going for a weapon it was turned in one frame, which looked
/// like jumping about (the user's Vita session, 2026-12-22). What is left to turn.
fn turn_to(s: &mut ActorState, to: Vec2, creature: Option<f32>, dt: f32) -> f32 {
    let off = heading_off(s.rot_z, to);
    let most = combat_turn_rate(off, creature) * dt;
    s.rot_z += off.clamp(-most, most);
    off - off.clamp(-most, most)
}

/// Whether a blow may begin with its target `off` radians from the heading at `dist`:
/// CombatUtilities::IsTargetWithinStrikeAngle @fnv 0x009a6ae0 (combatutilities.cpp): the
/// hit cone (fCombatHitConeAngle, 35 degrees), three times as wide within 128 units.
fn within_strike_angle(off: f32, dist: f32) -> bool {
    let cone = STRIKE_CONE * if dist < 128.0 { 3.0 } else { 1.0 };
    off.abs().to_degrees() <= cone
}
const STRIKE_CONE: f32 = 35.0;

/// How far off its target a gunman may face and fire (3 degrees, the former port's
/// FIRE_FACING for weapons without an aim arc).
const FIRE_FACING: f32 = 3.0 * std::f32::consts::PI / 180.0;
/// Seconds a gunman fires at where it lost sight of the player (the original's
/// suppressive fire: CombatProcedureAttackRanged::Update @fnv 0x009d0a30, 2.0 s).
const SUPPRESS: f32 = 2.0;
/// Seconds until a fighter that found nobody where it looked goes by what its group knows
/// again; one alone has begun its search by then [design].
const LOOK_AGAIN: f32 = 3.0;
/// Seconds between two looks for a wall before the one under the crosshair.
const TARGET_LOOK: f32 = 0.2;
/// How much of the way to a body's middle must be free: its near side, not the floor or the
/// wall it lies or leans against.
const SHORT_OF: f32 = 0.97;
/// Seconds a fighter that no longer detects its target still knows where it is
/// (fCombatDetectionBufferTime, 10 s by default, not set in FalloutNV.esm: the group's known
/// place of its target follows it that long, CombatGroup::GetTargetDetectionLevel @fnv
/// 0x009887b0, fallout/ai/combat/combatgroup.cpp).
const KNOWN_FOR: f32 = 10.0;
/// Seconds without detecting it until the search begins (fCombatDetectionLostTime, 15 s by
/// default: CombatGroup::UpdateSearch @fnv 0x0098a580).
const SEARCH: f32 = 15.0;
/// A gunman's walk while it faces its target (a dodge, a step out of cover), units a second
/// [design: about the pace of the weapon types' walk clips].
const STEP_SPEED: f32 = 130.0;
/// Nearby bodies that can still get in the way of an engaged actor.
const BODY_RANGE: f32 = GIVE_UP + 256.0;
/// Bite reach beyond the creature's own bounding radius.
const REACH: f32 = 70.0;
/// How far past its reach a creature's blow still lands on a player moving away at the
/// moment of contact [design: the body's own reach plus a step; the original's attack
/// clips carry the creature forward, ours stand].
const MOVING_LEEWAY: f32 = 1.3;
/// The player's health before the game's rules are read (`crate::xp`).
pub const PLAYER_HEALTH: f32 = 100.0;
/// A dead actor takes this long to fall over.
const FALL_TIME: f32 = 0.6;
/// A fleeing actor runs until it is this far from the player, then cowers; it runs again
/// when the player comes within half of it [hypothesis: the half]. The distance is the
/// game's own, set per actor in [`Combat::flee_distance`] when it starts to flee
/// (fFleeDistanceExterior / fFleeDistanceInterior, CombatFormulas @fnv 0x00f61d40 /
/// 0x00f61d70, by NVForever `fnv_ai::goal::flee_distance`); this is that function's
/// standard distance, for an actor without one.
pub const FLEE_DISTANCE: f32 = 2048.0;

/// How near a weapon on the ground an actor going for it stands to pick it up, units
/// [NVForever `fnv_ai::rearm::ARRIVE_WITHIN` is 160 beyond the navmesh; here the item is
/// walked to itself: design].
pub const FETCH_REACH: f32 = 60.0;

// Shared firearm cycle after Actor::ReloadWeaponNV (ai/actor.cpp
// @fnv 0x008a83c0). Match NVForever engine/nvforever/src/npc_combat.rs:
// the weapon owns its magazine, AI supplies reserve, body guns require a clip.
#[derive(Clone)]
struct Magazine {
    weapon: u32,
    cycle: fnv_combat::attack::Cycle,
    reload: Option<String>,
    opener: Option<String>,
}

impl Magazine {
    fn advance(&mut self, tuning: &fnv_combat::CombatTuning, dt: f32) -> bool {
        let c = &mut self.cycle;
        let empty = c.magazine < c.ammo_use;
        if empty || c.reloading() || c.regen.is_some() {
            c.step(tuning, fnv_combat::attack::Input {
                trigger: false, reload: empty && !c.reloading() && c.regen.is_none(), dt, carried: u32::MAX / 2,
            });
        }
        c.reloading() || c.magazine < c.ammo_use
    }

    fn overlay(&self) -> Option<(String, f32)> {
        use fnv_combat::attack::Phase::*;
        let t = self.cycle.timing;
        let elapsed = match self.cycle.phase {
            Reloading { left } => t.reload - left,
            ReloadOpen { left, .. } => return Some((self.opener.clone()?, (t.rounds?.open - left).max(0.))),
            ReloadRound { left, .. } => t.rounds?.round - left,
            ReloadClose { left, .. } => t.rounds?.round + t.rounds?.close - left,
            _ => return None,
        };
        Some((self.reload.clone()?, elapsed.max(0.)))
    }
}

/// The sounds a gunman's reload reaches as its clip goes from `before` to `after` (clip,
/// seconds; `total` of a whole one), as the player's own ([`crate::weapon::RELOAD_SOUND_AT`]):
/// 0 as it begins.
fn reload_sounds(before: Option<(String, f32)>, after: Option<(String, f32)>, total: f32) -> Vec<usize> {
    let Some((clip, now)) = after else { return Vec::new() };
    let was = before.filter(|b| b.0 == clip && b.1 <= now).map(|b| b.1);
    let mut out = if was.is_none() { vec![0] } else { Vec::new() };
    let was = was.unwrap_or(-1.0);
    out.extend(crate::weapon::RELOAD_SOUND_AT.iter().enumerate().filter(|(_, at)| was < **at * total && now >= **at * total).map(|(k, _)| k + 1));
    out
}

pub struct Combat {
    pub health: f32,
    /// The player's maximum health (by level, `crate::xp`).
    pub max_health: f32,
    /// Seconds since the player died (respawn after a few).
    pub dead_for: Option<f32>,
    /// What the crosshair is on: actor index (for the HUD).
    pub target: Option<usize>,
    /// Hit marker time left.
    pub hit_flash: f32,
    /// Actors that took a bite this attack cycle (one bite per cycle).
    bitten: Vec<(usize, u32)>,
    pub kills: u32,
    /// Creatures after the player within [`BATTLE_RADIUS`] this frame (battle music).
    pub engaged: usize,
    /// The player crouched: hostile actors notice from [`SNEAK_NOTICE`] of the distance,
    /// and a shot at one that has not noticed is a sneak attack.
    pub sneaking: bool,
    /// The stealth indicator: 0 hidden, 1 caution (a hostile actor near that has not
    /// noticed), 2 danger (one fights).
    pub danger: u8,
    /// NVForever's detection of the player by each actor near (by reference): 0 hidden,
    /// 1 noticed, 2 detected (`GameLayer::detection_round`), while `detect_live`: then a
    /// hostile actor fights only once it detects the player (or fights already), the
    /// indicator is the highest band any actor has the player in, and a shot at one that
    /// has not detected the player is a sneak attack. Without it, the old distance rule.
    pub detect: HashMap<u32, u8>,
    /// Each gunman's spread cone (half-angle, degrees) with the gun it fights with, by
    /// reference (`GameLayer::npc_cone`): its shots are traced through it.
    pub cones: HashMap<u32, f32>,
    /// The same aimed down the sights (`arms::Sights`): without the unaimed penalty.
    pub aimed_cones: HashMap<u32, f32>,
    pub detect_live: bool,
    chases: HashMap<usize, Chase>,
    /// Fighters that lost sight of the player: where they saw it last and the seconds since.
    lost: HashMap<usize, (Vec3, f32)>,
    /// Paths found and not found (for the log).
    pub paths: (u32, u32),
    /// Hostile actors and their guns.
    pub arms: Arms,
    /// A creature's natural damage and centre-to-centre reach, by reference.
    pub natural_attacks: HashMap<u32, NaturalAttack>,
    /// Creatures' own clips for their weapons, and the guns built into them.
    pub stances: crate::stances::Stances,
    /// Who cannot walk (a turret): it fights from where it stands.
    pub fixed: std::collections::HashSet<u32>,
    pub creature_catalogue: Catalogue,
    creature_swings: HashMap<u32, Swing>,
    /// Actors NVForever's rules say would not attack the player (factions, companions,
    /// Sunny Smiles's dog): the port's own rule (aggressive creatures attack) gives way.
    pub peaceful: std::collections::HashSet<u32>,
    /// Actors fleeing from the player (NVForever's rules: a cowardly one, a child; by
    /// reference), and whether each cowers now, far enough off.
    pub fleeing: HashMap<u32, bool>,
    /// Of [`Self::fleeing`], those who run from one of the cast (its index), not the player.
    pub flee_from: HashMap<u32, usize>,
    /// Disarmed actors going for a weapon on the ground (by reference): where it lies.
    /// They run there and stand by it, holding their attacks (`World::rearm_frame` picks
    /// it up).
    pub fetch: HashMap<u32, Vec3>,
    /// Actors NVForever has fighting another actor, not the player (by reference): the
    /// one they fight (an index into the actor set) and the weapon they hold, if a gun or
    /// a melee weapon of the arms list. They chase, swing and shoot at it as at the player,
    /// their blows going to [`Events::npc_hits`] [NVForever combat AI: `combat_target_of`].
    pub rivals: HashMap<u32, (usize, Option<u32>)>,
    /// Live player fights only, one per participating reference. The weapons
    /// table also contains preloaded actors who have never acquired a target.
    player_fights: std::collections::HashSet<u32>,
    /// The gunmen that dodge, keep their range and take cover (by reference; those that can
    /// walk, `World::npc_takes_up_fight`).
    pub tactics: HashMap<u32, Fighter>,
    /// How those who fight hand to hand time their blows (by reference).
    pub strikers: HashMap<u32, Striker>,
    /// Fighters holding a block now, by reference (the player's blows on them are
    /// mitigated from the front).
    pub npc_blocking: std::collections::HashSet<u32>,
    /// NVForever's rules run: who turns hostile when hit is theirs to say.
    pub rules_decide: bool,
    /// Actors using a stimpak (by reference): they stand and hold their fire.
    pub healing: std::collections::HashSet<u32>,
    /// Actors carrying out a weapon use (a package's or a script's): the fight
    /// leaves them, and their arms, to it.
    pub using_weapon: std::collections::HashSet<u32>,
    /// Actors playing a hit reaction: its clip, how far in, its length (`World` starts them
    /// by NVForever's stagger rule). It breaks off what it did and does nothing else.
    pub flinches: HashMap<usize, (String, f32, f32)>,
    /// Gunmen with an up or down aim laid over them, and its clip (`set_tilt`).
    tilted: HashMap<usize, String>,
    /// The player is striking or shooting, and is holding up a block.
    pub player_attacking: bool,
    pub player_blocking: bool,
    /// Who looks for the player it lost ([`Combat::sync_searches`]).
    searching: std::collections::HashSet<u32>,
    /// Who looked where it last knew the player to be and found nobody, with the seconds
    /// until it asks its comrades again ([`LOOK_AGAIN`]).
    given_up: HashMap<u32, f32>,
    /// Those still drawing their weapon ([`crate::carry`]): they do not strike or fire yet.
    pub drawing: std::collections::HashSet<u32>,
    /// The one last under the crosshair, when it is looked at again, and whether in sight.
    target_look: (usize, f32, bool),
    /// The player strikes no blow that could be blocked: weapon away, or a gun in hand.
    pub player_harmless: bool,
    /// How fast each creature turns, radians a second (its record's; `None` in the map's
    /// place: [`CREATURE_TURN`]), by actor.
    pub turn_rates: HashMap<usize, f32>,
    /// How long each gunman has been on its present side step, for its clip.
    stepping: HashMap<usize, (usize, f32)>,
    /// Seconds before each gunman's next shot.
    aim: HashMap<usize, f32>,
    /// Rounds of the burst each gunman with an automatic weapon is firing.
    burst: HashMap<usize, u32>,
    /// Each fighter's combat style's Semi-Auto Firing Delay multipliers (min, max), by
    /// reference (set when it takes up the fight; (1, 1) without).
    pub delay_mult: HashMap<u32, (f32, f32)>,
    /// How far each fleeing actor runs from the player before it cowers (the game's flee
    /// distance for where it is), by reference; [`FLEE_DISTANCE`] without.
    pub flee_distance: HashMap<u32, f32>,
    /// Seconds since each gunman's last shot (its attack clip shows for a moment).
    since_shot: HashMap<usize, f32>,
    /// Where the attack clip of those firing a weapon that spins is ([`crate::arms::NpcGun::spin`]).
    spinning: HashMap<usize, f32>,
    magazines: HashMap<usize, Magazine>,
    magazine_defs: HashMap<u32, Magazine>,
    reload_tuning: Option<fnv_combat::CombatTuning>,
    weapon_attacks: HashMap<u32, WeaponAttack>,
    /// Each skeleton's body parts (by its cooked file name): a shot's damage is the part's.
    pub parts: HashMap<String, Vec<crate::vats::Part>>,
    /// VATS and the player's flying projectiles feed their hits into the regular update.
    pub queued_parts: Vec<(f32, PartHit)>,
    /// The directions of this frame's shot's projectiles (the gun's spread, a shotgun's
    /// pellets); empty: one along the view.
    pub pellets: Vec<Vec3>,
    /// The next shot's reach when shorter than a gun's (a melee strike), taken with it.
    pub shot_range: Option<f32>,
    /// The actors of the place within [`NEAR_RADIUS`] of the player, made again every
    /// [`NEAR_EVERY`] seconds or when the player moves on or changes place: the fight
    /// looks only at them (it went through all 5,364 placed actors every frame, 8 ms a
    /// frame on the Vita, 2026-11-28).
    near: Vec<usize>,
    bodies: Vec<Option<Body>>,
    near_age: f32,
    near_key: Option<(Place, Vec3)>,
    rng: u32,
}

/// The fight's near list: its radius (past the farthest a fight goes on, [`GIVE_UP`], and
/// the shots' reach), how often it is made again, and how far the player may move first.
const NEAR_RADIUS: f32 = 9000.0;
const NEAR_EVERY: f32 = 0.5;
const NEAR_MOVE: f32 = 600.0;

/// Fighting this near counts for the battle music (`fCombatMusicNearCombatOuterRadius`).
pub const BATTLE_RADIUS: f32 = 2000.0;

/// One of the player's hits on a body part.
#[derive(Clone, Debug)]
pub struct PartHit {
    pub actor: usize,
    /// The part's name (empty when none was near the line) and its damage multiplier.
    pub part: String,
    pub mult: f32,
    /// Crouched at an actor that had not noticed.
    pub sneak: bool,
    pub unaware: bool,
    pub vats: bool,
    /// Projectiles in the shot (its damage is shared among them).
    pub projectiles: u32,
    /// Projectiles that hit this part together, as with a successful VATS shotgun shot.
    pub landed: u32,
    /// Weapon and ammo at the moment the attack was fired, for deferred hits.
    pub source: Option<(u32, Option<u32>)>,
}

/// What happened this frame (for the log).
#[derive(Default)]
pub struct Events {
    pub shots: u32,
    pub hits: Vec<(String, f32, bool)>,
    pub bites: Vec<(String, f32)>,
    /// The actors hit (index, killed) and those that bit, for their sounds.
    pub hit_actors: Vec<(usize, bool)>,
    /// Each of the player's hits: the actor, the damage dealt, whether on the head (for
    /// NVForever's `Game::hit`, phase 6).
    pub dealt: Vec<(usize, f32, bool)>,
    pub bite_actors: Vec<(usize, Option<&'static str>)>,
    /// Gunmen's shots (actor, hit), for their sounds and the log.
    /// (gunman, hit, damage, where on the player's body it struck when traced).
    pub npc_shots: Vec<(usize, bool, f32, Vec<Vec3>)>,
    /// Those who came to where they last knew the player to be and found nobody: their
    /// search begins (`Game::begin_search`).
    pub gave_up: Vec<u32>,
    /// A contact or release key was reached by an armed NPC (actor slot, weapon).
    pub npc_attacks: Vec<(usize, u32, Attack, bool)>,
    /// A gunman's reload reached its weapon's sound `reload<n>` (gunman, weapon, n; 0: it began).
    pub npc_reloads: Vec<(usize, u32, usize)>,
    /// A release key reached by an actor throwing at another (thrower, target, weapon).
    pub npc_throws: Vec<(usize, usize, u32)>,
    /// The player's hits by part, for the game's damage formula (`newvitas`
    /// `gamecombat`): what `dealt` holds, with the part and how the hit was made.
    pub part_hits: Vec<PartHit>,
    /// The lines of the player's projectiles that struck no actor (for their impacts on
    /// the world), and where those that did struck (actor, part's bone).
    pub misses: Vec<Vec3>,
    pub struck: Vec<(usize, Option<usize>)>,
    /// The player's shots that struck a corpse (the body, the bone): they may take a part.
    pub corpse_hits: Vec<(usize, Option<usize>)>,
    pub player_died: bool,
    /// Fleeing actors that stopped far enough off this frame (to cower: an idle the game
    /// picks, `Game::flee_idle`).
    pub cower: Vec<usize>,
    /// One actor's blow or shot that reached another ([`Combat::rivals`]), for the game's
    /// rules (`newvitas` deals it through NVForever: health, death, the limb it took).
    pub npc_hits: Vec<NpcHit>,
}

/// fallout/ai/actor.cpp Actor::Kill @fnv 0x0089d900 and Actor::GetLastHitData
/// @fnv 0x008a5270. A spawn owns at most one pending killing impact. Keep the
/// actual shot direction when available, even if the player subsequently turns.
#[derive(Default)]
pub struct KillingImpacts(HashMap<usize, (usize, Vec3)>);

impl KillingImpacts {
    pub fn record(&mut self, victim: usize, killed: bool, bone: Option<usize>, direction: Vec3) {
        if let (true, Some(bone)) = (killed, bone) {
            self.0.entry(victim).or_insert((bone, direction));
        }
    }

    pub fn take(&mut self, victim: usize) -> Option<(usize, Vec3)> {
        self.0.remove(&victim)
    }
}

/// An actor's blow on another actor (not the player).
#[derive(Clone, Debug, PartialEq)]
pub struct NpcHit {
    /// Muzzle and resolved point on the victim, only for traced hits.
    pub trace: Option<(Vec3, Vec3)>,
    /// How many projectiles the shot had; this is one of them.
    pub pellets: u32,
    /// Another projectile of a shot already heard.
    pub echo: bool,
    pub attacker: usize,
    pub target: usize,
    /// The weapon (a gun's shot, a melee weapon's strike); none for a creature's bite.
    pub weapon: Option<u32>,
    /// Its raw damage (a bite's, the gun's).
    pub raw: f32,
    /// A gun's shot (its sound), else a blow.
    pub shot: bool,
    /// A power attack (the creature's).
    pub power: bool,
}

impl NpcHit {
    /// Actor::GetShouldAttackActor @fnv 0x008b06d0, fallout/ai/actor.cpp.
    /// The attacked branch needs the attacker, even when it was not hostile
    /// on sight. Friendly fire and assistance are resolved by Game::attacked_by.
    pub fn reaction(&self, victim: u32, by: u32, at: Vec3, died: bool) -> Option<(u32,u32,[f32;3])> {
        (!died && self.raw > 0.0 && victim != by).then_some((victim, by, at.to_array()))
    }
}

impl Combat {
    /// The fighters standing inside one another after the last step: whom, how deep (test scripts).
    pub fn overlaps(&self) -> Vec<(u32, u32, f32)> {
        body_spacing::overlaps(&self.bodies)
    }

    /// Where actor `i`'s weapon `weapon` fires from: the node its record names on the
    /// creature it is built into (WEAP NNAM), as posed now. None for a weapon in hand.
    pub fn muzzle(&self, actors: &mut ActorSet, i: usize, weapon: u32) -> Option<Vec3> {
        let (bone, at) = self.stances.muzzle(&actors.placed.get(i)?.skeleton, weapon)?;
        let k = actors.bone_tree(i)?.1.iter().position(|n| n.replace(' ', "_").eq_ignore_ascii_case(bone))?;
        let m = *actors.bones_drawn(i)?.1.get(k)?;
        Some(m.transform_point3(at.into())).filter(|p| p.is_finite())
    }

    pub fn register_magazine(&mut self, id: u32, stats: &fnv_combat::data::WeaponStats, def: &crate::weapon::WeaponDef,
        tuning: &fnv_combat::CombatTuning) {
        let duration = |key: &str| def.clips.get(key)?.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.);
        let reload_len = duration("tp_reload_len").or_else(|| def.clips.contains_key("tp_reload").then_some(def.reload));
        let open_len = duration("tp_reloadstart_len");
        use fnv_combat::attack::{Cycle, ClipTiming, Timing};
        if def.thrown || def.melee.is_some() || stats.clip_size == 0 || stats.ammo_use == 0 ||
            !fnv_combat::body_weapon::has_magazine(stats.embedded, reload_len) { return; }
        let clips = ClipTiming { reload_len: reload_len.or(Some(def.reload)), reload_open_len: open_len,
            reload_hit: def.clips.get("tp_reload_hit").or_else(|| def.clips.get("fp_reload_hit")).and_then(|v| v.parse().ok()),
            ..Default::default() };
        let cycle = Cycle::new(stats, Timing::of(stats, &clips, tuning), false, stats.clip_size);
        self.reload_tuning.get_or_insert_with(|| tuning.clone());
        self.magazine_defs.insert(id, Magazine { weapon: id, cycle,
            reload: def.clips.get("tp_reload").cloned(), opener: def.clips.get("tp_reloadstart").cloned() });
    }

    /// The body part of actor `i` a line from `eye` along `dir` passes nearest, within
    /// 13 units of a head bone or 28 of another [design: about a head's and a limb's
    /// reach from their bones].
    pub fn part_hit(&self, actors: &mut ActorSet, i: usize, eye: Vec3, dir: Vec3) -> Option<&crate::vats::Part> {
        let (skel, bones) = actors.bones_world(i)?;
        let parts = self.parts.get(&skel)?;
        let d = dir.normalize_or_zero();
        // Each part a chain of capsules along its own bones (NVForever's hit volumes).
        if let Some((parents, names)) = actors.bone_tree(i).filter(|t| t.0.len() == bones.len()) {
            let size = actors.bounds(i).map_or(128.0, |b| b.1 * 2.0);
            let at: Vec<Vec3> = bones.iter().map(|m| m.w_axis.truncate()).collect();
            let found = part_struck(&parents, &names, &at, parts, size, eye, d);
            return found.map(|k| &parts[k]);
        }
        let mut best: Option<(f32, &crate::vats::Part)> = None;
        for p in parts {
            let Some(m) = bones.get(p.bone) else { continue };
            let at = m.w_axis.truncate();
            let along = (at - eye).dot(d);
            if along <= 0.0 {
                continue;
            }
            let off = (at - (eye + d * along)).length();
            let reach = if p.head { 13.0 } else { 28.0 };
            if off < reach && best.is_none_or(|b| off / reach < b.0) {
                best = Some((off / reach, p));
            }
        }
        best.map(|b| b.1)
    }

    pub fn new() -> Combat {
        Combat { health: PLAYER_HEALTH, max_health: PLAYER_HEALTH, dead_for: None, target: None, hit_flash: 0.0, bitten: Vec::new(), kills: 0, engaged: 0, sneaking: false, danger: 0, detect: HashMap::new(), detect_live: false, cones: HashMap::new(), aimed_cones: HashMap::new(), chases: HashMap::new(), lost: HashMap::new(), paths: (0, 0), arms: Arms::default(), natural_attacks: HashMap::new(), creature_catalogue: Catalogue::default(), stances: Default::default(), fixed: Default::default(), creature_swings: HashMap::new(), peaceful: Default::default(), fleeing: HashMap::new(), flee_from: HashMap::new(), fetch: HashMap::new(), rivals: HashMap::new(), player_fights: Default::default(), tactics: HashMap::new(), strikers: HashMap::new(), npc_blocking: Default::default(), rules_decide: false, tilted: HashMap::new(), healing: Default::default(), using_weapon: Default::default(), flinches: HashMap::new(), player_attacking: false, player_blocking: false, searching: Default::default(), given_up: HashMap::new(), drawing: Default::default(), target_look: (usize::MAX, 0.0, false), player_harmless: false, turn_rates: HashMap::new(), stepping: HashMap::new(), aim: HashMap::new(), burst: HashMap::new(), delay_mult: HashMap::new(), flee_distance: HashMap::new(), since_shot: HashMap::new(), spinning: HashMap::new(), magazines: HashMap::new(), magazine_defs: HashMap::new(), reload_tuning: None, weapon_attacks: HashMap::new(), parts: HashMap::new(), queued_parts: Vec::new(), pellets: Vec::new(), shot_range: None, near: Vec::new(), bodies: Vec::new(), near_age: 0.0, near_key: None, rng: 0x2545_f491 }
    }

    /// A recycled render slot has no relationship to its last occupant.
    /// Drop both outgoing and incoming targets before another reference binds it.
    pub fn forget_spawn(&mut self, r: u32, i: usize) {
        self.chases.remove(&i);
        self.lost.remove(&i);
        self.flinches.remove(&i);
        self.tilted.remove(&i);
        self.stepping.remove(&i);
        self.aim.remove(&i);
        self.burst.remove(&i);
        self.since_shot.remove(&i);
        self.spinning.remove(&i);
        self.magazines.remove(&i);
        self.bitten.retain(|&(actor, _)| actor != i);
        self.queued_parts.retain(|(_, hit)| hit.actor != i);
        self.target = self.target.filter(|&target| target != i);
        self.near_age = NEAR_EVERY + 1.0;
        self.release_rivals(r, i);
        self.peaceful.remove(&r);
        self.fleeing.remove(&r);
        self.player_fights.remove(&r);
        self.arms.hostile.remove(&r);
        self.detect.remove(&r);
        self.cones.remove(&r);
        self.aimed_cones.remove(&r);
        self.given_up.remove(&r);
        self.natural_attacks.remove(&r);
        self.creature_swings.remove(&r);
        self.fetch.remove(&r);
        self.tactics.remove(&r);
        self.strikers.remove(&r);
        self.npc_blocking.remove(&r);
        self.delay_mult.remove(&r);
        self.weapon_attacks.remove(&r);
    }

    /// fallout/ai/actor.cpp Actor::HandleHealthDamage @fnv 0x008be0a0 and
    /// Actor::Kill @fnv 0x0089d900. Commit a confirmed death immediately,
    /// without waiting for the background status scan to reach the victim.
    pub fn apply_npc_damage(&mut self, victim: u32, slot: usize, state: &mut ActorState, health: f32, max: f32, died: bool) {
        state.max_health = max.max(1.0);
        state.health = health.max(0.0);
        if died {
            state.dead = true;
            state.health = 0.0;
            self.release_rivals(victim, slot);
        }
    }

    /// Actor::GetCombatTarget @fnv 0x008a0360, fallout/ai/actor.cpp.
    /// Drop both sides of the old pairing before the next package update.
    pub fn release_rivals(&mut self, dead: u32, slot: usize) {
        // fallout/ai/combatcontroller.cpp CombatController::StopCombat
        // @fnv 0x0097f4d0 clears the old procedures when the target is gone.
        // Damage can be resolved again before the next animation update.
        self.rivals.retain(|&id, (target, _)| {
            if id != dead && *target != slot {
                return true;
            }
            self.npc_blocking.remove(&id);
            if let Some(striker) = self.strikers.get_mut(&id) {
                striker.end_block();
            }
            false
        });
    }

    /// fallout/ai/actor.cpp Actor::GetShouldAttackActor @fnv 0x008b06d0
    /// distinguishes a relationship from a fight. Cooked arms describe
    /// equipment, not whether this actor currently controls combat movement.
    pub fn fighting(&self, id: u32) -> bool {
        (self.player_fights.contains(&id) && !self.searching.contains(&id)) || self.rivals.contains_key(&id) || self.fleeing.contains_key(&id)
    }

    /// Where each chaser's way leads next: (actor's index, the next point of its way).
    pub fn next_steps(&self) -> impl Iterator<Item = (usize, Vec3)> + '_ {
        self.chases.iter().filter_map(|(&i, c)| Some((i, *c.way.first()?)))
    }

    /// Actor::ShouldTalkTo @fnv 0x00893190, fallout/ai/actor.cpp.
    pub fn may_greet(&self, id: u32, vertical: f32, interior: bool) -> bool {
        !self.fighting(id) && (!interior || vertical.abs() <= 90.0)
            && (!self.arms.hostile.contains_key(&id) || self.peaceful.contains(&id))
    }

    /// Actor::GetCombatTarget @fnv 0x008a0360, fallout/ai/actor.cpp. Once the live
    /// rules have settled a detection round, an equipment record cannot
    /// start a parallel fight with the player behind the controller's back.
    fn targets_player(&self, id: u32, natural_hostile: bool) -> bool {
        if self.rules_decide && self.detect_live {
            return self.player_fights.contains(&id) && !self.fleeing.contains_key(&id);
        }
        !self.peaceful.contains(&id) && (natural_hostile || self.arms.hostile.contains_key(&id))
    }

    /// Whether `id` is after the player now (not running away, not after someone else).
    pub fn chases_player(&self, id: u32) -> bool {
        self.player_fights.contains(&id) && !self.fleeing.contains_key(&id) && !self.rivals.contains_key(&id)
    }

    /// Those of the player's fight that lost the player and look for it now, as the rules'
    /// `lost` says: their search walks them, place after place, until it gives up
    /// (CombatProcedureSearch::Update @fnv 0x009d8d40,
    /// fallout/ai/combat/combatproceduresearch.cpp), not this fight.
    pub fn sync_searches(&mut self, mut lost: impl FnMut(u32) -> bool) {
        self.searching.clear();
        let searching = self.player_fights.iter().copied().filter(|&r| !self.rivals.contains_key(&r) && !self.fleeing.contains_key(&r) && lost(r));
        self.searching.extend(searching);
    }

    /// What the fight has actor `i` (`r`) do now, for the test script's `where`.
    #[doc(hidden)]
    pub fn describe(&self, r: u32, i: usize) -> String {
        let chase = self.chases.get(&i).map(|c| (c.way.len(), c.to, c.failed, c.blocked));
        format!("fights player {} searching {} peaceful {} using {} lost {:?} detect {:?} chase {chase:?} aim {:?} flinch {} fixed {} tactics {:?}",
            self.player_fights.contains(&r), self.searching.contains(&r), self.peaceful.contains(&r), self.using_weapon.contains(&r),
            self.lost.get(&i), self.detect.get(&r), self.aim.get(&i), self.flinches.contains_key(&i), self.fixed.contains(&r), self.tactics.get(&r))
    }

    pub fn track_player_fight(&mut self, r: u32) {
        self.player_fights.insert(r);
    }

    /// Actor::StopCombat, decomp src/fallout/ai/actor.cpp @fnv 0x008a06c0.
    /// Drop the actor from the player's combat list when the rules engine
    /// ends this fight or selects a different enemy. Leave unrelated actors
    /// and their original equipment alone. The regular idle path ends clips.
    pub fn sync_player_fights(&mut self, mut still_fighting: impl FnMut(u32) -> bool, mut ended: impl FnMut(u32)) {
        self.player_fights.retain(|&r| {
            if still_fighting(r) {
                return true;
            }
            self.arms.hostile.remove(&r);
            self.peaceful.insert(r);
            self.npc_blocking.remove(&r);
            self.weapon_attacks.remove(&r);
            self.creature_swings.remove(&r);
            self.tactics.remove(&r);
            self.strikers.remove(&r);
            self.fetch.remove(&r);
            self.delay_mult.remove(&r);
            self.cones.remove(&r);
            self.aimed_cones.remove(&r);
            ended(r);
            false
        });
    }

    /// Only start a run once. Repeated detection must not reset a cowering actor.
    pub fn begin_flight(&mut self, r: u32) -> bool {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.fleeing.entry(r) {
            slot.insert(false);
            true
        } else {
            false
        }
    }

    /// The rules engine owns flight lifetime. A previous fight must not
    /// override the next decision for this reference or affect its neighbours.
    pub fn sync_flights(&mut self, mut active: impl FnMut(u32) -> bool, mut ended: impl FnMut(u32) -> Option<usize>) {
        self.fleeing.retain(|&r, _| {
            if active(r) {
                return true;
            }
            if let Some(i) = ended(r) {
                self.chases.remove(&i);
            }
            false
        });
        let fleeing = &self.fleeing;
        self.flee_from.retain(|r, _| fleeing.contains_key(r));
    }

    pub fn committed_weapon(&self, actor: u32) -> Option<u32> {
        self.weapon_attacks.get(&actor).filter(|a| a.elapsed >= 0.0).map(|a| a.weapon)
    }

    /// Whether actor `i` has not noticed the player: by its detection of them, whatever it is
    /// doing, seated and asleep too (CheckCriticalStrike @fnv 0x009b7060,
    /// fallout/ai/combat/hitdata.cpp); without the detection rules, one that stands or walks.
    pub fn unaware(&self, actors: &ActorSet, i: usize) -> bool {
        let id = actors.placed[i].form_id;
        if self.chases.contains_key(&i) || self.aim.contains_key(&i) || self.arms.hostile.contains_key(&id) {
            return false;
        }
        if self.detect_live {
            return self.detect.get(&id).copied().unwrap_or(0) < 2;
        }
        matches!(actors.states[i].clip, Clip::Idle | Clip::Walk)
    }

    pub fn queue_vats_hit(&mut self, actor: usize, damage: f32, part: &crate::vats::Part, source: (u32, Option<u32>), pellets: u32, unaware: bool) {
        let pellets = pellets.max(1);
        self.queued_parts.push((damage * part.mult, PartHit {
            actor, part: part.name.clone(), mult: part.mult, sneak: self.sneaking && unaware, unaware,
            vats: true, projectiles: pellets, landed: pellets, source: Some(source),
        }));
    }

    /// One frame. `eye` and `dir` are the camera's; `shot` the damage of a round the
    /// player's weapon fired this frame (`crate::weapon::Gun`); `ground(x, y)` the
    /// landscape's height outside.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, actors: &mut ActorSet, place: Place, eye: Vec3, dir: Vec3, feet: Vec3, shot: Option<f32>, dt: f32, ground: &dyn Fn(f32, f32) -> Option<f32>, nav: Option<&NavWorld>, sight: &mut dyn FnMut(Vec3, Vec3) -> bool, solid_clear: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Events {
        let mut ev = Events::default();
        self.hit_flash = (self.hit_flash - dt).max(0.0);
        if let Some(t) = self.dead_for.as_mut() {
            *t += dt;
        }
        let alive = self.dead_for.is_none();
        // The near list.
        self.near_age += dt;
        let stale = match self.near_key {
            Some((p, at)) => p != place || (at - feet).length() > NEAR_MOVE || self.near_age > NEAR_EVERY,
            None => true,
        };
        if stale {
            if self.near_key.is_some_and(|(p, _)| p != place) {
                self.weapon_attacks.clear();
                self.flinches.clear();
                self.creature_swings.clear();
            }
            actors.near_of(place, feet, NEAR_RADIUS, self.chases.keys().chain(self.aim.keys()).copied(), &mut self.near);
            self.near_age = 0.0;
            self.near_key = Some((place, feet));
        }
        let near = std::mem::take(&mut self.near);
        // Who is under the crosshair: not through a wall (looked at again a few times a
        // second, and at once for another one).
        self.target = actors.hit_in(near.iter().copied(), place, eye, dir, SHOT_RANGE).filter(|&(i, t)| {
            self.target_look.1 -= dt;
            if self.target_look.0 != i || self.target_look.1 <= 0.0 {
                self.target_look = (i, TARGET_LOOK, sight(eye, eye + dir * (t * SHORT_OF)));
            }
            self.target_look.2
        }).map(|h| h.0);
        let mut hits: Vec<(usize, f32, String, PartHit)> = Vec::new();
        for (d, ph) in std::mem::take(&mut self.queued_parts) {
            let name = ph.part.clone();
            hits.push((ph.actor, d, name, ph));
        }
        if let (true, Some(damage)) = (alive, shot) {
            ev.shots += 1;
            // Each projectile along its own line (the spread; a shotgun's pellets), the
            // shot's damage shared among them.
            let lines: Vec<Vec3> = if self.pellets.is_empty() { vec![dir] } else { std::mem::take(&mut self.pellets) };
            let n = lines.len() as u32;
            let range = self.shot_range.take().unwrap_or(SHOT_RANGE);
            for d in lines {
                // The shot stops at the first thing it meets: a wall or the ground before the
                // body takes it (a miss, whose mark goes on that wall), as the original's
                // projectile picks its path (Projectile::PickSceneGraph @fnv 0x009c5ba0). Before,
                // the player's bullets went through walls and rocks (seen 2026-12-23, run139).
                let live = actors.hit_in(near.iter().copied(), place, eye, d, range).filter(|&(_, t)| sight(eye, eye + d * (t * SHORT_OF)));
                // A corpse nearer than what the line meets stops it.
                if let Some((ci, t, bone)) = actors.corpse_in(near.iter().copied(), place, eye, d.normalize_or_zero(), range) {
                    if live.is_none_or(|l| t < l.1) && sight(eye, eye + d.normalize_or_zero() * (t * SHORT_OF)) {
                        ev.corpse_hits.push((ci, Some(bone)));
                        ev.struck.push((ci, Some(bone)));
                        continue;
                    }
                }
                let Some(i) = live.map(|h| h.0) else {
                    ev.misses.push(d);
                    continue;
                };
                ev.struck.push((i, self.part_hit(actors, i, eye, d).map(|p| p.bone)));
                // The part the shot's line passes nearest (its bone), within its reach: the
                // head doubles a human's damage (BPTD damage multipliers).
                let (mult, part) = match self.part_hit(actors, i, eye, d) {
                    Some(p) => (p.mult, p.name.clone()),
                    None => (1.0, String::new()),
                };
                let unaware = self.unaware(actors, i);
                let sneak = self.sneaking && unaware;
                let mut name = part.clone();
                if sneak {
                    name = if name.is_empty() { "sneak attack".into() } else { format!("{name}, sneak attack") };
                }
                let k = if sneak { SNEAK_ATTACK } else { 1.0 };
                hits.push((i, damage / n as f32 * mult * k, name, PartHit { actor: i, part, mult, sneak, unaware, vats: false, projectiles: n, landed: 1, source: None }));
            }
        }
        self.pellets.clear();
        for (i, damage, part, ph) in hits {
            if !alive || actors.states[i].dead {
                continue;
            }
            {
                ev.part_hits.push(ph);
                ev.dealt.push((i, damage, part.contains("Head")));
                let s = &mut actors.states[i];
                s.health -= damage;
                self.hit_flash = 0.15;
                let killed = s.health <= 0.0;
                if killed {
                    s.dead = true;
                    s.clip = Clip::Idle;
                    self.kills += 1;
                } else if !self.rules_decide {
                    // Without the game's rules, a shot actor turns on the player (NVForever's
                    // provocation "Grudge": "it was attacked"); without a gun it comes to
                    // fight up close. With them, the game decides (a friend forgives a few
                    // hits; one that turns fights with its own weapon, `World::hit_reactions`):
                    // before, a friend hit once came at the player bare-handed at once.
                    self.arms.hostile.entry(actors.placed[i].form_id).or_insert(None);
                    self.peaceful.remove(&actors.placed[i].form_id);
                }
                let label = if part.is_empty() { actors.placed[i].name.clone() } else { format!("{} ({part})", actors.placed[i].name) };
                ev.hits.push((label, s.health.max(0.0), killed));
                ev.hit_actors.push((i, killed));
            }
        }
        // Creatures.
        self.engaged = 0;
        let mut danger = 0u8;
        let mut bodies = std::mem::take(&mut self.bodies);
        bodies.clear();
        bodies.extend(near.iter().map(|&i| {
            let p = &actors.placed[i];
            let s = &actors.states[i];
            if p.place != place || s.dead || s.fall > 0.0 || actors.hidden.contains(&i) || s.pos.distance_squared(feet) > BODY_RANGE * BODY_RANGE {
                return None;
            }
            let (radius, height) = actors.movement_body_size(i);
            let (radius, along) = actors.movement_bound(i).map_or((radius, Vec2::ZERO), body_spacing::shape);
            let along = Vec2::from_angle(-s.rot_z).rotate(along);
            Some(Body { id: p.form_id, feet: s.pos, radius, along, height, movable: false })
        }));
        if alive {
            bodies.push(Some(Body { id: 0x14, feet, radius: nvv_phys::RADIUS, along: Vec2::ZERO, height: nvv_phys::HEIGHT, movable: false }));
        }
        let ground_at = |pos: Vec3| ground(pos.x, pos.y);
        // Rebuild this frame's guards. Flight, a weapon change or leaving
        // the near list can otherwise bypass the melee procedure's release.
        self.npc_blocking.clear();
        let mut tilted_now: Vec<usize> = Vec::new();
        for (slot, &i) in near.iter().enumerate() {
            let form = actors.placed[i].form_id;
            // Its turn on the spot, set again below while it turns.
            let prev_turn = actors.turning.remove(&i);
            if actors.placed[i].place != place || actors.hidden.contains(&i) {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                continue;
            }
            let st = actors.states[i];
            // Out cold (knocked out, unconscious): lying, out of the fight (the game's
            // knockouts, `World::knockouts_frame`, lay it down and stand it up).
            if !st.dead && st.fall > 0.0 {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                continue;
            }
            // Staggered by a hit: its reaction plays whole, its swing or aim broken off.
            if !st.dead {
                if let Some((clip, t, len)) = self.flinches.get_mut(&i) {
                    *t += dt;
                    if *t < *len {
                        let (clip, t) = (clip.clone(), *t);
                        actors.full_attack(i, Some((&clip, t)));
                        actors.overlay.remove(&i);
                        self.weapon_attacks.remove(&form);
                        self.creature_swings.remove(&form);
                        continue;
                    }
                    self.flinches.remove(&i);
                    actors.full_attack(i, None);
                }
            }
            if st.dead {
                self.flinches.remove(&i);
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                if st.fall < 1.0 {
                    let s = &mut actors.states[i];
                    s.fall = (s.fall + dt / FALL_TIME).min(1.0);
                }
                continue;
            }
            if self.healing.contains(&form) {
                actors.full_attack(i, None);
                actors.overlay.remove(&i);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                let s = &mut actors.states[i];
                if s.clip != Clip::Idle && s.clip != Clip::Sit {
                    s.clip = Clip::Idle;
                    s.anim_t = 0.0;
                }
                s.anim_t += dt;
                continue;
            }
            let creature = actors.placed[i].attack.is_some().then(|| self.turn_rates.get(&i).copied().unwrap_or(CREATURE_TURN));
            // A fleeing one runs from its enemy along the navmesh, and cowers once far off.
            if let Some(&cowering) = self.fleeing.get(&actors.placed[i].form_id) {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                actors.overlay.remove(&i);
                self.aim.remove(&i);
                self.burst.remove(&i);
                let feet = self.flee_from.get(&form).filter(|&&j| j != i).and_then(|&j| actors.states.get(j)).map_or(feet, |s| s.pos);
                let dist = (st.pos - feet).truncate().length();
                let speed = if self.fixed.contains(&form) { 0.0 } else { actors.run_speed(i).unwrap_or(CREATURE_SPEED) };
                let gait = actors.gait(i);
                let s = &mut actors.states[i];
                let flee = self.flee_distance.get(&form).copied().unwrap_or(FLEE_DISTANCE);
                if dist >= flee || (cowering && dist >= flee * 0.5) {
                    if !cowering {
                        self.fleeing.insert(actors.placed[i].form_id, true);
                        self.chases.remove(&i);
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                        ev.cower.push(i);
                    }
                    s.anim_t += dt;
                    continue;
                }
                if cowering {
                    self.fleeing.insert(actors.placed[i].form_id, false);
                }
                if let Some(b) = &mut bodies[slot] {
                    b.movable = true;
                }
                // A point a few metres on, away from the enemy; along the navmesh when
                // there is a way there, else straight.
                let away = (s.pos - feet).truncate().normalize_or(glam::Vec2::X);
                let goal = s.pos + Vec3::new(away.x, away.y, 0.0) * 400.0;
                let mut target = goal;
                if let Some(nav) = nav {
                    let c = self.chases.entry(i).or_default();
                    c.repath -= dt;
                    if c.repath <= 0.0 {
                        c.repath = 0.6;
                        c.way = nav.path(s.pos, goal).unwrap_or_default();
                    }
                    while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                        c.way.remove(0);
                    }
                    if let Some(w) = c.way.first() {
                        target = *w;
                    }
                }
                let way = (target - s.pos).truncate();
                let moved = walk_around(s, creature, way, dt, speed, slot, &mut bodies, nav, &ground_at, solid_clear);
                let elapsed = gait_time(s, gait, moved, speed, dt);
                s.anim_t += elapsed;
                continue;
            }
            // Going for a weapon on the ground: along the navmesh to it, then standing by it.
            if let Some(&goal) = self.fetch.get(&actors.placed[i].form_id) {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                actors.overlay.remove(&i);
                self.aim.remove(&i);
                self.burst.remove(&i);
                let speed = if self.fixed.contains(&form) { 0.0 } else { actors.run_speed(i).unwrap_or(CREATURE_SPEED) };
                let gait = actors.gait(i);
                let s = &mut actors.states[i];
                let to = (goal - s.pos).truncate();
                if to.length() > 1.0 {
                    turn_to(s, to, creature, dt);
                }
                if to.length() <= FETCH_REACH {
                    self.chases.remove(&i);
                    if s.clip != Clip::Idle {
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                    }
                    s.anim_t += dt;
                    continue;
                }
                if let Some(b) = &mut bodies[slot] {
                    b.movable = true;
                }
                let mut target = goal;
                if let Some(nav) = nav {
                    let c = self.chases.entry(i).or_default();
                    c.repath -= dt;
                    if c.repath <= 0.0 {
                        c.repath = 0.5;
                        c.way = nav.path(s.pos, goal).unwrap_or_default();
                    }
                    while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                        c.way.remove(0);
                    }
                    if let Some(w) = c.way.first() {
                        target = *w;
                    }
                }
                let way = (target - s.pos).truncate();
                let moved = walk_around(s, creature, way, dt, speed, slot, &mut bodies, nav, &ground_at, solid_clear);
                let elapsed = gait_time(s, gait, moved, speed, dt);
                s.anim_t += elapsed;
                continue;
            }
            // One fighting another actor (NVForever's combat target): that actor's feet
            // stand for the player's below, its blows go to `npc_hits`.
            let rival = self.rivals.get(&form).copied().filter(|&(j, _)| j < actors.placed.len() && j != i && actors.placed[j].place == place && !actors.states[j].dead && !actors.hidden.contains(&j));
            let feet = rival.map_or(feet, |(j, _)| actors.states[j].pos);
            let alive = alive || rival.is_some();
            // Who is not fighting is settled first, cheaply (most of the place's actors).
            let p = &actors.placed[i];
            let form_id = p.form_id;
            let hostile = self.targets_player(form, p.aggression >= 1 && p.attack.is_some());
            let dist = (st.pos - feet).truncate().length();
            let full = NOTICE.max(p.aggro_radius as f32);
            let notice = if self.sneaking { full * SNEAK_NOTICE } else { full };
            let band = self.detect.get(&p.form_id).copied();
            if self.detect_live {
                danger = danger.max(band.unwrap_or(0));
            } else if hostile && alive && dist < full && st.clip == Clip::Idle && !self.chases.contains_key(&i) && !self.aim.contains_key(&i) {
                danger = danger.max(1);
            }
            // With NVForever's detection: it fights once it detects the player (a band it
            // was not measured in yet keeps the distance rule), and goes on while it chases.
            let notices = match (self.detect_live, band) {
                (true, Some(b)) => b >= 2,
                _ => dist < notice,
            };
            // A gunman standing to aim plays its idle under the aim: it fights too.
            let pursuing = self.chases.get(&i).is_some_and(|c| c.blocked || st.clip != Clip::Idle);
            // One the rules have in a fight knows where its target is, seen or not: told to
            // fight (StartCombat, a comrade's call) with its back to the player, it turns and
            // goes there (CombatTarget keeps the target's last known place, seen or not;
            // CombatProcedureAttackRanged::Update @fnv 0x009d0a30). Before, it stood where it
            // was: this fight waited for it to see the player, its walk for this fight.
            if notices || !self.player_fights.contains(&form) {
                self.given_up.remove(&form);
            } else if let Some(t) = self.given_up.get_mut(&form) {
                *t -= dt;
                if *t <= 0.0 {
                    self.given_up.remove(&form);
                }
            }
            let told = self.rules_decide && self.player_fights.contains(&form) && !self.given_up.contains_key(&form);
            let fighting = pursuing || self.aim.contains_key(&i) || st.clip == Clip::Attack || told;
            // Out of its sight (NVForever's detection no longer has the player detected), a
            // gunman fires at where it saw the player last for SUPPRESS seconds (the
            // original's suppressive fire, CombatProcedureAttackRanged::Update @fnv
            // 0x009d0a30, its state 3, 2.0 s). It knows where the player is for KNOWN_FOR
            // seconds and goes there, a creature at once (CombatProcedureAttackMelee::
            // HandleAdvance @fnv 0x009ce1d0 goes for the target itself); then to the last
            // place it knew, and from SEARCH seconds on it searches. Before, the place was
            // fixed the moment the player was lost: a gecko at the player's side, out of its
            // own narrow view, ran back and forth and bit once in 4 seconds.
            let (feet, dist, lost_for) = if rival.is_none() && self.detect_live && hostile && alive && !notices && fighting {
                let l = self.lost.entry(i).or_insert((feet, 0.0));
                l.1 += dt;
                let shoots = self.arms.hostile.get(&form).copied().flatten().is_some_and(|w| !self.arms.attacks.contains_key(&w));
                if l.1 < KNOWN_FOR && !(shoots && l.1 < SUPPRESS) {
                    l.0 = feet;
                }
                (l.0, (st.pos - l.0).truncate().length(), Some(l.1))
            } else {
                if rival.is_none() && notices {
                    self.lost.remove(&i);
                }
                (feet, dist, None)
            };
            let searched = lost_for.is_some_and(|t| t >= SEARCH);
            // Whether it no longer knows where its target is: it strikes only at one it does.
            let unknown = lost_for.is_some_and(|t| t >= KNOWN_FOR);
            let using = self.using_weapon.contains(&form);
            let engaged = !using && !(rival.is_none() && self.searching.contains(&form)) && match rival {
                Some(_) => dist < GIVE_UP,
                None => hostile && alive && !searched && (notices || (fighting && dist < GIVE_UP) || (!self.detect_live && st.clip != Clip::Idle && dist < GIVE_UP)),
            };
            if searched && self.player_fights.contains(&form) {
                // Nobody there: the search goes on from here (CombatProcedureSearch::Update
                // @fnv 0x009d8d40), not after it stood out the rules' timer.
                self.given_up.insert(form, LOOK_AGAIN);
                ev.gave_up.push(form);
            }
            if !engaged {
                self.lost.remove(&i);
            }
            if !engaged {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                if !using {
                    actors.overlay.remove(&i);
                }
                // Only what the fight itself set is undone: a walk or a run NVForever's AI
                // gives the actor stays (resetting it each frame froze walkers on their clip's
                // first frame, 2026-11-28).
                if st.clip == Clip::Attack || self.chases.contains_key(&i) || self.aim.contains_key(&i) {
                    self.bitten.retain(|&(actor, _)| actor != i);
                    self.chases.remove(&i);
                    self.aim.remove(&i);
                    self.burst.remove(&i);
                    let s = &mut actors.states[i];
                    s.clip = Clip::Idle;
                    s.anim_t = 0.0;
                }
                // Idle clips are only seen near the camera.
                if dist < nvv_render::actors::ACTOR_DISTANCE {
                    actors.states[i].anim_t += dt;
                }
                continue;
            }
            if rival.is_none() {
                if dist < BATTLE_RADIUS {
                    self.engaged += 1;
                }
                danger = 2;
            }
            if let Some(b) = &mut bodies[slot] {
                b.movable = st.clip != Clip::Sit;
            }
            let weapon = match rival {
                Some((_, w)) => w,
                None => self.arms.hostile.get(&form).copied().flatten(),
            };
            let mut gun = match rival {
                Some((_, w)) => w.and_then(|w| self.arms.guns.get(&w)).cloned(),
                None => self.arms.gun_of(p.form_id).cloned(),
            };
            // A creature holds and fires it with its own clips, over its whole body.
            let own_clips = gun.as_mut().is_some_and(|g| self.stances.dress(&p.skeleton, g));
            // Where its line to its target starts: a person's eyes, a creature's middle.
            let eye = if own_clips { actors.bounds(i).map_or(GUNMAN_EYE, |b| (b.0.z - st.pos.z).max(20.0)) } else { GUNMAN_EYE };
            let special = weapon.and_then(|w| Some((w, *self.arms.attacks.get(&w)?)));
            let natural = self.natural_attacks.get(&form).copied();
            let (natural_damage, reach) = natural.map_or_else(|| {
                (p.damage as f32, actors.bounds(i).map_or(60.0, |(_, r)| r * 0.6) + REACH)
            }, |a| (a.damage, a.reach));
            // The reaches are for a target the player's size, between centres; a bigger one's
            // front is that much nearer (the original's distance is less both forward lengths,
            // CombatUtilities::GetAttackerTargetExtentSum @fnv 0x009a6770). Before, a person
            // with bare fists never came within reach of a large animal.
            let bulk = rival.and_then(|(j, _)| near.iter().position(|&k| k == j)).and_then(|k| bodies[k])
                .map_or(0.0, |b| (b.radius + b.along.length() - nvv_phys::RADIUS).max(0.0));
            let reach = reach + bulk;
            // What its target is doing, as its next blow is decided (`Striker::strikes`).
            let foe = match rival {
                Some((j, _)) => {
                    let r = actors.placed[j].form_id;
                    let gun = self.arms.hostile.get(&r).copied().flatten().is_some_and(|w| !self.arms.attacks.get(&w).is_some_and(|a| matches!(a.kind, Attack::Melee { .. })));
                    crate::tactics::Foe {
                        attacking: self.committed_weapon(r).is_some() || self.creature_swings.get(&r).is_some_and(|s| s.active.is_some()),
                        blocking: self.npc_blocking.contains(&r),
                        harmless: gun || actors.states[j].fall > 0.0 || !self.fighting(r),
                        unaware: !self.fighting(r),
                    }
                }
                None => crate::tactics::Foe { attacking: self.player_attacking, blocking: self.player_blocking, harmless: self.player_harmless, unaware: false },
            };
            let strikes = (weapon.is_none() && natural.is_some()).then(|| self.creature_catalogue.rigs.get(&p.skeleton)).flatten();
            // Allow the actor to finish its current clip when the player dodges, and
            // check the hit only at contact. Test the wall only at start and contact.
            if let (Some(natural), Some(strikes)) = (natural, strikes) {
                let height = bodies[slot].map_or(72.0, |body| body.height);
                let from = st.pos + Vec3::Z * (height * 0.55).clamp(20.0, 96.0);
                let until = (height * 0.65).clamp(36.0, 76.0);
                // (Not where it lost the player: nobody is there.)
                let in_range = !unknown && dist <= reach && (feet.z - st.pos.z).abs() <= until;
                let swing = self.creature_swings.entry(form).or_default();
                let speed = if self.fixed.contains(&form) { 0.0 } else { actors.run_speed(i).unwrap_or(CREATURE_SPEED) };
                let s = &mut actors.states[i];
                let held_back = swing.active.is_none()
                    && in_range
                    && self.strikers.get_mut(&form).is_some_and(|f| !f.strikes(foe, false, &mut self.rng, dt));
                if held_back {
                    // It stands before its target until then.
                    if s.clip != Clip::Idle {
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                    }
                    s.anim_t += dt;
                    let to = (feet - s.pos).truncate();
                    if to.length_squared() > 1.0 {
                        turn_to(s, to, creature, dt);
                    }
                    actors.full_attack(i, None);
                    continue;
                }
                // Its body turns after its target first (within the strike cone a blow begins).
                let to = (feet - s.pos).truncate();
                let turns = swing.active.is_none() && in_range && dt > 0.0 && !within_strike_angle(heading_off(s.rot_z, to), dist);
                if turns {
                    // In reach but not facing it: it stands and turns first
                    // (CombatProcedureAttackMelee::HandleEngage @fnv 0x009cd430 asks
                    // IsTargetWithinStrikeAngle), not running round it meanwhile.
                    turn_to(s, to, creature, dt);
                    if s.clip != Clip::Idle {
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                    }
                    s.anim_t += dt;
                    actors.full_attack(i, None);
                    continue;
                }
                if swing.active.is_none() && in_range && dt > 0.0 && sight(from, feet + Vec3::Z * 48.0) {
                    self.rng ^= self.rng << 13;
                    self.rng ^= self.rng >> 17;
                    self.rng ^= self.rng << 5;
                    swing.begin(strikes, ((self.rng % 1000) as f32) < natural.power_chance * 1000.0);
                }
                if swing.active.is_some() && to.length_squared() > 1.0 && !unknown {
                    turn_to(s, to, creature, dt);
                }
                if let Some((index, time, contact)) = swing.step(strikes, dt) {
                    let strike = &strikes[index];
                    s.clip = Clip::Attack;
                    s.anim_t = time;
                    // It keeps after a player who walks off while it swings, as the
                    // original's creatures lunge with their attacks: before, a walk out of
                    // reach for the moment of contact meant no creature ever hit a moving
                    // player (2026-12-02).
                    if dist > reach * 0.6 {
                        lunge(s, (feet - s.pos).truncate(), dt, speed, slot, &mut bodies, nav, &ground_at, solid_clear);
                    }
                    let dist = (s.pos - feet).truncate().length();
                    let in_range = !unknown && dist <= reach * MOVING_LEEWAY && (feet.z - s.pos.z).abs() <= until;
                    if contact && in_range {
                        let forward = Vec2::new(s.rot_z.sin(), s.rot_z.cos());
                        let toward = (feet - st.pos).truncate().normalize_or(forward);
                        if forward.dot(toward) >= 0.0 && sight(from, feet + Vec3::Z * 48.0) {
                            match rival {
                                Some((j, _)) => ev.npc_hits.push(NpcHit { trace: None, pellets: 1, echo: false, attacker: i, target: j, weapon: None, raw: natural.damage, shot: false, power: strike.power }),
                                None => {
                                    self.health -= natural.damage;
                                    ev.bites.push((p.name.clone(), natural.damage));
                                    ev.bite_actors.push((i, strike.power.then_some("AttackPower")));
                                }
                            }
                        }
                    }
                    actors.full_attack(i, Some((&strike.clip, time)));
                    continue;
                }
            } else {
                self.creature_swings.remove(&form);
            }
            let attack_len = actors.clip_length(i, Clip::Attack).unwrap_or(1.0).max(0.3);
            let mut retreat = false;
            if let (Some((weapon, attack)), Some(gun)) = (special, &gun) {
                let (min, max) = match attack.kind {
                    Attack::Melee { reach } => (0.0, reach + bulk),
                    Attack::Throw { min, max } => (min, max),
                };
                retreat = dist < min;
                let in_range = !unknown
                    && (min..=max).contains(&dist)
                    && sight(st.pos + Vec3::Z * eye, feet + Vec3::Z * 80.0);
                let committed = self.committed_weapon(form) == Some(weapon);
                let drawing = self.drawing.contains(&form);
                // A blow begins only with the target within the strike cone; until then it turns
                // (CombatUtilities::IsTargetWithinStrikeAngle @fnv 0x009a6ae0).
                let turns = matches!(attack.kind, Attack::Melee { .. }) && !within_strike_angle(heading_off(actors.states[i].rot_z, (feet - st.pos).truncate()), dist);
                let waiting = (drawing || matches!(attack.kind, Attack::Melee { .. }))
                    && in_range
                    && !self.weapon_attacks.contains_key(&form)
                    && (drawing || turns || self.strikers.get_mut(&form).is_some_and(|f| !f.strikes(foe, gun.block_clip.is_some(), &mut self.rng, dt)));
                // Its block, held while it waits (MeleeDecision's block, `Striker::strikes`).
                let guards = waiting && self.strikers.get(&form).is_some_and(|f| f.blocking());
                if guards {
                    self.npc_blocking.insert(form);
                } else if let Some(f) = self.strikers.get_mut(&form) {
                    f.end_block();
                }
                if waiting {
                    // It holds its weapon ready before its target until then, or its block.
                    let s = &mut actors.states[i];
                    if s.clip != Clip::Idle {
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                    }
                    s.anim_t += dt;
                    let to = (feet - s.pos).truncate();
                    if to.length_squared() > 1.0 {
                        turn_to(s, to, creature, dt);
                    }
                    let t = s.anim_t;
                    let hold = if guards { gun.block_clip.as_deref().or(gun.aim_clip.as_deref()) } else { gun.aim_clip.as_deref() };
                    actors.full_attack(i, hold.map(|file| (file, t)));
                    continue;
                }
                if in_range || committed {
                    // Its blow is a power attack by its combat style's chance, for a person
                    // with a melee weapon that has one (CheckForwardPowerAttack @fnv
                    // 0x009cf090 and CanDoPowerAttack @fnv 0x009cf420,
                    // fallout/ai/combat/combatprocedureattackmelee.cpp).
                    if self.weapon_attacks.get(&form).is_none_or(|a| a.weapon != weapon) {
                        let chance = self.strikers.get(&form).map_or(0.0, |f| f.style.power);
                        let power = creature.is_none()
                            && matches!(attack.kind, Attack::Melee { .. })
                            && self.arms.power.contains_key(&weapon)
                            && crate::tactics::unit(&mut self.rng) < chance;
                        self.weapon_attacks.insert(form, WeaponAttack { weapon, elapsed: -0.3, power });
                    }
                    let attack_state = self.weapon_attacks.get_mut(&form).expect("just put in");
                    let power = self.arms.power.get(&weapon).filter(|_| attack_state.power);
                    let attack = power.map_or(attack, |p| p.1);
                    if attack_state.step(dt, attack) && in_range {
                        match rival {
                            Some((j, _)) if matches!(attack.kind, Attack::Throw { .. }) => ev.npc_throws.push((i, j, weapon)),
                            Some((j, _)) => ev.npc_hits.push(NpcHit { trace: None, pellets: 1, echo: false, attacker: i, target: j, weapon: Some(weapon), raw: gun.damage, shot: false, power: power.is_some() }),
                            None => {
                                ev.npc_attacks.push((i, weapon, attack.kind, power.is_some()));
                                if matches!(attack.kind, Attack::Melee { .. }) {
                                    self.health -= gun.damage;
                                }
                            }
                        }
                    }
                    let elapsed = attack_state.elapsed;
                    let s = &mut actors.states[i];
                    s.clip = Clip::Attack;
                    let to = (feet - s.pos).truncate();
                    if to.length_squared() > 1.0 {
                        turn_to(s, to, creature, dt);
                    }
                    s.anim_t = elapsed.max(0.0);
                    if elapsed >= attack.duration {
                        self.weapon_attacks.remove(&form);
                    }
                    let clip = if elapsed < 0.0 { gun.aim_clip.as_deref() } else { power.map(|p| p.0.as_str()).or(gun.attack_clip.as_deref()) };
                    actors.full_attack(i, clip.map(|file| (file, elapsed.clamp(0.0, attack.duration - 0.001))));
                    continue;
                }
            }
            self.weapon_attacks.remove(&form);
            actors.full_attack(i, None);
            let gun = gun.filter(|_| special.is_none());
            let target = ShotBody::new(feet, gun.as_ref().and(rival).map(|(j, _)| actors.movement_body_size(j)));
            let s = &mut actors.states[i];
            let mut anim_dt = dt;
            if let Some(chase) = self.chases.get_mut(&i) {
                chase.blocked = false;
            }
            // Check the gunman's line to the same point used for pitch and spread.
            let band = gun.as_ref().zip(self.tactics.get(&form)).and_then(|(g, f)| g.reach.band(&f.style));
            let fire_from = gun.as_ref().map(|g| match band {
                // CombatProcedureAttackRanged::Update (@fnv 0x009d0a30): up to the weapon's
                // absolute range.
                Some(b) => b.absolute.min(GIVE_UP),
                None => (g.range * STAND_OFF).min(1500.0),
            });
            let in_sight = match fire_from {
                // Searching: it goes to the place, its weapon down.
                _ if lost_for.is_some_and(|t| t >= SUPPRESS) => false,
                // Close shots still require a clear line. Use the same
                // condition for the player and another actor.
                Some(d) if dist <= d || dist <= reach * 2.0 => sight(s.pos + Vec3::Z * eye, target.aim()),
                _ => false,
            };
            // Its tactics: where it goes between its shots, and whether it holds them.
            let order = match (band, nav, self.tactics.get_mut(&form)) {
                (Some(band), Some(nav), Some(f)) => {
                    let lost_way = self.chases.get(&i).is_some_and(|c| c.failed);
                    let now = Now { feet: s.pos, target: feet, sees: in_sight, band, lost_way };
                    Some(f.step(now, &mut Ground { nav, sight: &mut *sight }, &mut self.rng, dt))
                }
                _ => None,
            };
            let Order { go, close, hold_fire } = order.unwrap_or_default();
            // Closing in, or running to cover: the weapon is down. Hidden, it waits.
            let in_sight = in_sight && !hold_fire;
            let waits = go.is_none() && hold_fire && !close;
            let magazine = gun.as_ref().filter(|g| !own_clips || g.reload_clip.is_some()).and(weapon).and_then(|w| self.magazine_defs.get(&w));
            let mut loading = false;
            if let (Some(template), Some(tuning)) = (magazine, &self.reload_tuning) {
                let mag = self.magazines.entry(i).or_insert_with(|| template.clone());
                if mag.weapon != template.weapon { *mag = template.clone(); }
                let before = mag.overlay();
                loading = mag.advance(tuning, dt);
                let after = mag.overlay();
                ev.npc_reloads.extend(reload_sounds(before, after, mag.cycle.timing.reload).into_iter().map(|n| (i, template.weapon, n)));
            }
            // The gunman's arms: the weapon held out while it aims, its attack clip for a
            // moment after each shot, the run with the weapon (the base clip) while it runs.
            if let (Some(g), true) = (&gun, in_sight || waits) {
                let since = self.since_shot.get(&i).copied().unwrap_or(f32::MAX);
                let sights = g.sights_at(s.pos.distance(feet));
                let clips = sights.map_or((&g.attack_clip, g.aim_clip.as_ref()), |x| (&x.attack, Some(&x.aim)));
                let over = match clips {
                    // An automatic's loop runs on through its burst; one shot's clip plays out.
                    (Some(a), _) if own_clips && g.automatic && since < ATTACK_SHOWN => Some((a.clone(), s.anim_t % g.attack_length.unwrap_or(1.0))),
                    // One that spins goes round between its keys through the shots, then runs down;
                    // it starts at the first shot, a person not spinning it up first [as
                    // NVForever attack_anims.rs, `LOOP_HOLD`].
                    (Some(a), _) if !own_clips && g.spin.is_some_and(|k| spin_on(&mut self.spinning, i, k, g.attack_length, since, dt)) => Some((a.clone(), self.spinning[&i])),
                    (Some(a), _) if (own_clips || g.spin.is_none()) && since < g.attack_length.unwrap_or(ATTACK_SHOWN) => Some((a.clone(), since)),
                    (_, Some(a)) => Some((a.clone(), s.anim_t)),
                    _ => None,
                };
                match over {
                    Some((clip, t)) if own_clips => actors.full_attack(i, Some((&clip, t))),
                    Some(o) => {
                        actors.overlay.insert(i, o);
                    }
                    None => {
                        actors.overlay.remove(&i);
                    }
                }
                let s = &actors.states[i];
                // Aimed up or down at a target above or below it: the up or down aim laid
                // over as far as it pitches (as the player's body, `thirdperson`).
                let flat_d = (feet - s.pos).truncate().length().max(1.0);
                let pitch = (target.aim().z - (s.pos.z + eye)).atan2(flat_d);
                let (up, down) = sights.map_or((&g.aim_up_clip, &g.aim_down_clip), |x| (&x.up, &x.down));
                let tilt = if pitch > 0.0 { up } else { down };
                tilted_now.push(i);
                set_tilt(&mut actors.idle_layer, &mut self.tilted, i, tilt.as_deref().filter(|_| pitch.abs() > 0.05).map(|c| (c, s.anim_t, (pitch.abs() / AIM_PITCH_FULL).min(1.0))));
            } else {
                actors.overlay.remove(&i);
                set_tilt(&mut actors.idle_layer, &mut self.tilted, i, None);
            }
            if loading {
                self.burst.remove(&i);
                let clip = self.magazines.get(&i).and_then(Magazine::overlay);
                if own_clips {
                    if let (Some((_, t)), Some(own)) = (clip, gun.as_ref().and_then(|g| g.reload_clip.as_deref())) {
                        actors.full_attack(i, Some((own, t)));
                    }
                } else if let Some(clip) = clip {
                    actors.overlay.insert(i, clip);
                    set_tilt(&mut actors.idle_layer, &mut self.tilted, i, None);
                }
            }
            if let Some(t) = self.since_shot.get_mut(&i) {
                *t += dt;
            }
            let s = &mut actors.states[i];
            // Face the player: z rotation clockwise from north, turning at the combat turn
            // rate (NVForever fnv_ai::alert, measured on the original: a person 225 degrees
            // a second, 275 with the target more than a quarter turn off; a creature twice
            // the 240 standing rate). It fires only facing its target (the original's
            // RangedCanShoot @fnv 0x009d1de0 asks IsWithinAimLimits). Before, it turned at
            // once and could fire the frame it noticed a player behind it.
            let to = (feet - s.pos).truncate();
            let mut facing = true;
            let mut turned = 0.0;
            let before_turn = s.rot_z;
            if to.length() > 1.0 {
                let left = turn_to(s, to, creature, dt);
                turned = heading_off(before_turn, to) - left;
                facing = left.abs() <= FIRE_FACING;
            }
            // A person turning on the spot steps round in the turn clip (its legs; the aim
            // stays on its arms) instead of spinning in its idle [fnv_actor
            // player_clips::turn_clips; design: shown from TURN_SHOWN on].
            if let (None, Some((left, right)), true) = (creature, &self.arms.turn, dt > 0.0 && (turned / dt).abs() > TURN_SHOWN) {
                let clip = if turned > 0.0 { right } else { left };
                let t = prev_turn.filter(|(c, _)| c == clip).map_or(0.0, |p| p.1) + dt;
                actors.turning.insert(i, (clip.clone(), t));
            }
            let s = &mut actors.states[i];
            // A side step: it walks there facing its target, in its weapon's walk that way,
            // and shoots on.
            if let (Some(post), Some(nav), Some(g)) = (go.filter(|p| !p.run), nav, &gun) {
                let c = self.chases.entry(i).or_default();
                if c.to != Some(post.at) {
                    *c = Chase { to: Some(post.at), ..Default::default() };
                    match nav.path(s.pos, post.at) {
                        Some(w) => c.way = w,
                        None => c.failed = true,
                    }
                }
                while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                    c.way.remove(0);
                }
                if let Some(w) = c.way.first() {
                    let (facing, way) = (s.rot_z, (*w - s.pos).truncate());
                    let moved = walk_around(s, creature, way, dt, STEP_SPEED, slot, &mut bodies, Some(nav), &ground_at, solid_clear);
                    s.rot_z = facing;
                    let forward = Vec2::new(facing.sin(), facing.cos());
                    let (ahead, right) = (way.dot(forward), way.dot(Vec2::new(forward.y, -forward.x)));
                    let side = if right.abs() > ahead.abs() { if right > 0.0 { 3 } else { 2 } } else if ahead > 0.0 { 0 } else { 1 };
                    let t = self.stepping.entry(i).or_insert((side, 0.0));
                    if t.0 != side {
                        *t = (side, 0.0);
                    }
                    t.1 += moved / STEP_SPEED;
                    if let Some(clip) = &g.step_clips[side] {
                        // Its legs only: the aim and the shot stay on its arms. Over the whole
                        // body, a weapon without a walk of its own that way (a rifle, backwards)
                        // took the unarmed walk's arms and hung from the hand at the hip.
                        actors.turning.insert(i, (clip.clone(), t.1));
                    }
                }
            } else {
                self.stepping.remove(&i);
            }
            let speed = if self.fixed.contains(&form) { 0.0 } else { actors.run_speed(i).unwrap_or(CREATURE_SPEED) };
            let gait = actors.gait(i);
            let s = &mut actors.states[i];
            if !in_sight {
                // The trigger let go: the next pull starts a fresh burst.
                self.burst.remove(&i);
            }
            if waits || (go.is_some_and(|p| !p.run) && !in_sight) {
                if s.clip != Clip::Idle {
                    s.clip = Clip::Idle;
                    s.anim_t = 0.0;
                }
            } else if let (Some(g), true) = (&gun, in_sight) {
                if s.clip != Clip::Idle {
                    s.clip = Clip::Idle;
                    s.anim_t = 0.0;
                }
                let t = self.aim.entry(i).or_insert(DRAW_TIME + (i % 5) as f32 * 0.25);
                *t -= dt;
                if *t <= 0.0 && (!facing || loading || self.drawing.contains(&form)) {
                    // Ready, still turning: it fires once it faces its target.
                    *t = 0.0;
                } else if *t <= 0.0 {
                    self.rng ^= self.rng << 13;
                    self.rng ^= self.rng >> 17;
                    self.rng ^= self.rng << 5;
                    let unit = (self.rng % 10_000) as f32 / 10_000.0;
                    let mult = self.delay_mult.get(&form_id).copied().unwrap_or((1.0, 1.0));
                    // What this frame ran past the shot counts toward a burst's next one, as the
                    // player's (`Gun::update`) [UpdateAutoFire @fnv 0x00929df0].
                    let past = (-*t).clamp(0.0, dt.min(g.delay));
                    *t = if !g.paced {
                        g.delay * FIRE_SLOWER + AIM_TIME
                    } else if g.automatic {
                        // A burst of 0.4 s of fire, then a pause [NVForever fnv_combat::burst].
                        let fired = self.burst.entry(i).or_insert(0);
                        *fired += 1;
                        if *fired >= fnv_combat::vats::burst_shots(g.fire_rate) {
                            *fired = 0;
                            g.delay + fnv_combat::burst::pause(mult, unit)
                        } else {
                            g.delay - past
                        }
                    } else {
                        // The weapon's cycle, then its Semi-Automatic Fire Delay [NVForever
                        // npc_combat: `pull_in`].
                        let (lo, hi) = (g.semi_delay[0] * mult.0, g.semi_delay[1] * mult.1);
                        g.delay + (lo + (hi - lo).max(0.0) * unit).max(0.0)
                    };
                    self.rng ^= self.rng << 13;
                    self.rng ^= self.rng >> 17;
                    self.rng ^= self.rng << 5;
                    // Fire at where the player was last seen finds nobody there.
                    // The shot leaves the muzzle inside the gunman's spread cone (NVForever's gun
                    // spread formula for its skill and weapon) toward the target's chest, and
                    // hits when its line passes through the target's body (the original traces
                    // its shot: CombatProcedureAttackRanged::Update @fnv 0x009d0a30, TraceShot).
                    // Without a cone, the former roll.
                    let muzzle = s.pos + Vec3::Z * eye;
                    // Each projectile of a shotgun along a line of its own, each a hit of its
                    // own against the armour (NVForever nvf-play combat.rs).
                    let pellets = g.pellets.max(1);
                    let mut struck: Vec<Vec3> = Vec::new();
                    // Held up to the eye, its spread is the aimed one.
                    let aimed = g.sights_at(s.pos.distance(feet)).is_some();
                    let cone = aimed.then(|| self.aimed_cones.get(&form)).flatten().or_else(|| self.cones.get(&form)).copied();
                    let hit = lost_for.is_none()
                        && match cone {
                            Some(cone) => {
                                for k in 0..pellets {
                                    if k > 0 {
                                        self.rng ^= self.rng << 13;
                                        self.rng ^= self.rng >> 17;
                                        self.rng ^= self.rng << 5;
                                    }
                                    let (u1, u2) = spread_sample(self.rng);
                                    struck.extend(shot_point(muzzle, target, cone, u1, u2, sight));
                                }
                                !struck.is_empty()
                            }
                            None => (self.rng % 1000) as f32 / 1000.0 < crate::arms::hit_chance(g, dist),
                        };
                    let landed = if struck.is_empty() { 1.0 } else { struck.len() as f32 / pellets as f32 };
                    let dmg = g.damage * crate::arms::NPC_DAMAGE * landed;
                    if let Some(mag) = self.magazines.get_mut(&i).filter(|m| Some(m.weapon) == weapon) {
                        mag.cycle.magazine = mag.cycle.magazine.saturating_sub(mag.cycle.ammo_use);
                    }
                    self.since_shot.insert(i, 0.0);
                    if let Some(f) = self.tactics.get_mut(&form) {
                        f.shots = f.shots.wrapping_add(1);
                    }
                    match rival {
                        // Every shot is heard; a hit is dealt by the game's rules.
                        Some((j, w)) => {
                            let one = NpcHit { attacker: i, target: j, weapon: w, raw: if hit { g.damage } else { 0.0 }, shot: true, power: false, trace: None, pellets: 1, echo: false };
                            if struck.is_empty() {
                                ev.npc_hits.push(one.clone());
                            }
                            for (k, p) in struck.into_iter().enumerate() {
                                ev.npc_hits.push(NpcHit { raw: g.damage / pellets as f32, trace: Some((muzzle, p)), pellets, echo: k > 0, ..one.clone() });
                            }
                        }
                        None => {
                            if hit {
                                self.health -= dmg;
                            }
                            ev.npc_shots.push((i, hit, if hit { dmg } else { 0.0 }, struck));
                        }
                    }
                }
            } else if special.is_some() || strikes.is_some() || (dist > reach && !(s.clip == Clip::Attack && dist <= reach * MOVING_LEEWAY * 1.5)) {
                // The next waypoint of the way to the player (straight at the player without one).
                let goal = if retreat {
                    s.pos + (s.pos - feet).with_z(0.0).normalize_or(Vec3::Y) * 320.0
                } else {
                    go.map_or(feet, |p| p.at)
                };
                let mut target = goal;
                if let Some(c) = self.chases.get_mut(&i) {
                    c.out = if c.kept_out { c.out + dt } else { 0.0 };
                    // Under a target out of its reach it stands and looks up at it; then it
                    // backs off and watches from there, until there is a way again. Before,
                    // the pack ran back and forth below.
                    let away = c.out >= NO_WAY && dist < WATCH_FROM;
                    if c.kept_out && !away && (dist <= reach || c.out >= NO_WAY) {
                        c.repath -= dt;
                        if c.repath <= 0.0 {
                            if let Some(nav) = nav {
                                c.repath = 0.5;
                                c.kept_out = out_of_reach(nav, s.pos, feet, reach, nav.path(s.pos, feet).as_deref());
                            }
                        }
                        c.blocked = true;
                        if s.clip != Clip::Idle {
                            s.clip = Clip::Idle;
                            s.anim_t = 0.0;
                        }
                        s.anim_t += dt;
                        continue;
                    }
                    if away {
                        let back = (s.pos - feet).with_z(0.0).normalize_or(Vec3::Y);
                        target = nav.and_then(|n| n.footing(s.pos + back * 200.0, 200.0)).unwrap_or(s.pos + back * 200.0);
                    }
                }
                let backs_off = target != goal;
                if let Some(nav) = nav.filter(|_| !backs_off || self.chases.get(&i).is_some_and(|c| c.repath <= 0.0)) {
                    let c = self.chases.entry(i).or_default();
                    c.repath -= dt;
                    let to = go.map(|p| p.at);
                    if c.repath <= 0.0 || c.to != to {
                        c.repath = 0.5 + (i % 7) as f32 * 0.04;
                        (c.to, c.failed) = (to, false);
                        let way = nav.path(s.pos, goal);
                        c.kept_out = go.is_none() && !retreat && (gun.is_none() || special.is_some()) && dist < WATCH_WITHIN
                            && out_of_reach(nav, s.pos, feet, reach, way.as_deref());
                        match way {
                            Some(w) => {
                                c.way = w;
                                self.paths.0 += 1;
                            }
                            None => {
                                c.way.clear();
                                c.failed = to.is_some();
                                self.paths.1 += 1;
                            }
                        }
                    }
                    while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                        c.way.remove(0);
                    }
                    if let Some(w) = c.way.first().filter(|_| !backs_off) {
                        // A moving target may already have left the last path
                        // point. Do not wait there until the next path query.
                        if c.way.len() > 1 || w.truncate().distance(s.pos.truncate()) > speed * dt {
                            target = *w;
                        }
                    }
                }
                let way = (target - s.pos).truncate();
                // It turns to the way it runs, not to its target as well: turned to both in
                // one frame, its body swung back and forth between them.
                s.rot_z = before_turn;
                let mut moved = walk_around(s, creature, way, dt, speed, slot, &mut bodies, nav, &ground_at, solid_clear);
                if moved < 0.01 && dt > 0.0 && way.length_squared() > 1.0 {
                    // A nav edge can cross a small solid. Slide to one side on
                    // checked footing, keeping the side stable across frames.
                    if let Some(body) = bodies[slot] {
                        let step = way.normalize() * (dt * speed).min(way.length());
                        let side = if body.id & 1 == 0 { step.perp() } else { -step.perp() };
                        for turn in [side, -side] {
                            let clipped = body_spacing::clip(body, turn, &bodies);
                            if let Some(next) = adjusted_footing(body, clipped, nav, &ground_at, solid_clear) {
                                let delta = (next - s.pos).truncate();
                                moved = delta.length();
                                if moved > 0.01 {
                                    turn_to(s, delta, creature, dt);
                                    s.pos = next;
                                    bodies[slot].as_mut().unwrap().feet = next;
                                    break;
                                }
                            }
                        }
                    }
                }
                // Its clip keeps up with what its Speed Mult and armour make of its pace.
                anim_dt = gait_time(s, gait, moved, speed, dt) * actors.pace.get(&i).map_or(1.0, |p| p.fight);
                if s.clip == Clip::Idle {
                    if let Some(chase) = self.chases.get_mut(&i) {
                        chase.blocked = true;
                    }
                }
            } else {
                if s.clip != Clip::Attack {
                    // Actor::MeleeAttack, fallout/ai/actor.cpp @fnv 0x00899200:
                    // a new attack has its own contact, even on cycle zero.
                    self.bitten.retain(|&(actor, _)| actor != i);
                    s.clip = Clip::Attack;
                    s.anim_t = 0.0;
                }
                // Still after the player while it attacks (see the swing's above).
                if dist > reach * 0.6 {
                    lunge(s, (feet - s.pos).truncate(), dt, speed, slot, &mut bodies, nav, &ground_at, solid_clear);
                }
                let dist = (s.pos - feet).truncate().length();
                // One bite per attack cycle, halfway through it, if the player is in reach then.
                let cycle = (s.anim_t / attack_len) as u32;
                let into = s.anim_t - cycle as f32 * attack_len;
                let done = self.bitten.iter().any(|&(a, c)| a == i && c == cycle);
                if into >= attack_len * 0.5 && !done && !unknown && dist <= reach * MOVING_LEEWAY
                    && (feet.z - s.pos.z).abs() <= reach
                    && sight(s.pos + Vec3::Z * 32.0, feet + Vec3::Z * 32.0) {
                    self.bitten.retain(|&(a, _)| a != i);
                    self.bitten.push((i, cycle));
                    match rival {
                        Some((j, w)) => ev.npc_hits.push(NpcHit { trace: None, pellets: 1, echo: false, attacker: i, target: j, weapon: w.filter(|_| gun.is_none()), raw: natural_damage, shot: false, power: false }),
                        None => {
                            self.health -= natural_damage;
                            ev.bites.push((actors.placed[i].name.clone(), natural_damage));
                            ev.bite_actors.push((i, None));
                        }
                    }
                }
            }
            actors.states[i].anim_t += anim_dt;
        }
        // A tilt left on one that no longer aims (it died, fled, swings) comes off.
        let stale: Vec<usize> = self.tilted.keys().copied().filter(|i| !tilted_now.contains(i)).collect();
        for i in stale {
            set_tilt(&mut actors.idle_layer, &mut self.tilted, i, None);
        }
        // Resolve actors that were already overlapping, including stationary attackers
        // and enemies restored from an old save. Never move a bystander or the player.
        if dt > 0.0 {
            for (slot, &i) in near.iter().enumerate() {
                let Some(body) = bodies[slot].filter(|b| b.movable) else { continue };
                let shift = body_spacing::correction(body, &bodies, dt);
                let shift = body_spacing::clip(body, shift, &bodies);
                if let Some(pos) = adjusted_footing(body, shift, nav, &ground_at, solid_clear) {
                    actors.states[i].pos = pos;
                    bodies[slot] = Some(Body { feet: pos, ..body });
                }
            }
        }
        self.bodies = bodies;
        self.danger = danger;
        if alive && self.health <= 0.0 {
            self.health = 0.0;
            self.dead_for = Some(0.0);
            ev.player_died = true;
        }
        self.near = near;
        ev
    }

    /// Back to full health after dying (the caller moves the player).
    pub fn respawn(&mut self) {
        self.health = self.max_health;
        self.dead_for = None;
        self.bitten.clear();
        self.chases.clear();
        self.lost.clear();
        self.tactics.clear();
        self.strikers.clear();
        self.npc_blocking.clear();
        self.flinches.clear();
        self.stepping.clear();
        self.weapon_attacks.clear();
        self.creature_swings.clear();
    }
}

/// Actor `i`'s spinning weapon's clip a frame on, `since` seconds after its last shot; false once
/// it has run down.
fn spin_on(at: &mut HashMap<usize, f32>, i: usize, (fire, again): (f32, f32), length: Option<f32>, since: f32, dt: f32) -> bool {
    /// Shots no farther apart keep it turning [NVForever attack_anims.rs `LOOP_HOLD`, design].
    const HOLD: f32 = 0.4;
    let Some(t) = at.get(&i).map(|t| t + dt).or_else(|| (since < HOLD).then_some(fire)) else { return false };
    let t = if since < HOLD && t >= again { fire + (t - fire) % (again - fire) } else { t };
    if t >= length.unwrap_or(again + 0.8) {
        at.remove(&i);
        return false;
    }
    at.insert(i, t);
    true
}

/// A fresh shot changes the action sound used to decide who detected
/// the shooter. Do not settle an assault on measurements from before it.
/// HighProcess::SetActorsDetectionEvent (highprocess.cpp @fnv 0x00903e40)
/// records sound and time. Actor::GetDetectionLevelAgainstActor
/// (actor.cpp @fnv 0x008a0d10) uses the action in detection. Scheduling
/// the bounded measurement batch is specific to the port.
pub fn detection_work(measuring: bool, due: bool, hit: bool, stale: bool, pending: f64, current: f64) -> DetectWork {
    let loud = hit && pending > 0.0;
    DetectWork {
        start: (loud && stale) || (!measuring && (due || (hit && (stale || loud)))),
        all: hit && stale,
        wait: hit && !stale && (measuring || loud),
        next: loud && measuring && !stale && current <= 0.0,
    }
}

/// What [`detection_work`] asks of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectWork {
    /// A round begins now.
    pub start: bool,
    /// The round is measured whole in this frame: a hit with no measures to go by.
    pub all: bool,
    /// The hits wait for the round's end, a few frames.
    pub wait: bool,
    /// The round under way began before the shot: they wait for the one after it. It is
    /// never begun anew, or a machine gun's would not end.
    pub next: bool,
}

/// Actor::GetShouldAttackActor @fnv 0x008b06d0, fallout/ai/actor.cpp.
/// Check the active target, attackers and potential enemies. Idle actors
/// can start a fight. Rotate the less urgent checks under the Vita budget.
pub fn opponent<T>(sorted: &[T], round: usize, mut urgent: impl FnMut(&T) -> bool,
                   mut legal: impl FnMut(&T) -> bool) -> Option<&T> {
    let count = sorted.len();
    if count == 0 { return None; }
    let urgent = urgent(&sorted[0]);
    if urgent && legal(&sorted[0]) { return Some(&sorted[0]); }
    let rest = &sorted[usize::from(urgent)..];
    if rest.is_empty() { return None; }
    let start = round % rest.len();
    rest[start..].iter().chain(&rest[..start]).take(4).find(|p| legal(p))
}

/// Two NPC sight checks per slice. Rotate first observer every round so
/// the last guard in a three-person slice also measures threats.
pub fn observer_order(n: usize, round: usize) -> impl Iterator<Item=usize> {
    (0..n).map(move |i| (round % n + i) % n)
}

#[cfg(test)]
mod attack_tests {
    /// Off the mesh an actor stops with its front at a wall, slides along it, and goes up a
    /// bank of 50 degrees but no sheer rock.
    #[test]
    fn off_the_mesh_nobody_walks_into_a_wall_or_up_a_cliff() {
        let mut wall = |a: Vec3, b: Vec3| a.max(b).x < 100.0;
        let mut at = Vec3::ZERO;
        for _ in 0..60 {
            let step = Vec2::new(8.0, 0.0);
            at = super::footing_of(at, 20.0, 128.0, step, None, &|_| Some(0.0), &mut wall).unwrap_or(at);
        }
        assert!(at.x > 70.0 && at.x < 80.5, "{at}");
        for (steep, climbs) in [(1.19f32, true), (3.0, false)] {
            let land = |p: Vec3| Some((p.x - 40.0).max(0.0) * steep);
            let mut at = Vec3::ZERO;
            for _ in 0..60 {
                at = super::footing_of(at, 20.0, 128.0, Vec2::new(8.0, 0.0), None, &land, &mut |_, _| true).unwrap_or(at);
            }
            assert_eq!(at.z > 100.0, climbs, "{steep}: {at}");
        }
    }

    #[test]
    fn who_lost_the_player_is_left_to_its_search_until_it_finds_it() {
        let mut c = Combat::new();
        c.track_player_fight(10);
        c.track_player_fight(11);
        c.sync_searches(|r| r == 10);
        assert!(!c.fighting(10) && c.fighting(11), "the search walks it");
        assert!(c.chases_player(10), "still in the player's fight");
        c.sync_searches(|_| false);
        assert!(c.fighting(10), "found again");
    }

    #[test]
    fn loaded_weapon_cannot_override_a_live_target_or_ceasefire() {
        let mut c = Combat::new();
        c.arms.hostile.insert(10, Some(99));
        assert!(c.targets_player(10, false));
        c.rules_decide = true;
        c.detect_live = true;
        assert!(!c.targets_player(10, true));
        c.track_player_fight(10);
        assert!(c.targets_player(10, false));
        c.begin_flight(10);
        assert!(!c.targets_player(10, true));
        c.sync_player_fights(|_|false, |_|{});
        assert!(!c.targets_player(10, true));
    }

    #[test]
    fn helper_and_enemy_magazines_reload_independently() {
        let mut combat = Combat::new();
        let stats = fnv_combat::data::WeaponStats { clip_size: 6, ammo_use: 1, ..Default::default() };
        let tuning = fnv_combat::CombatTuning::default();
        let def = crate::weapon::WeaponDef::parse("tp_reload load\ntp_reload_len 1");
        combat.register_magazine(1, &stats, &def, &tuning);
        let mut empty = combat.magazine_defs[&1].clone();
        empty.cycle.magazine = 0;
        assert!(empty.advance(&tuning, 0.1));
        assert_eq!(empty.overlay().unwrap().0, "load");
        assert_eq!(combat.magazine_defs[&1].cycle.magazine, 6);
        for _ in 0..11 { empty.advance(&tuning, 0.1); }
        assert_eq!(empty.cycle.magazine, 6);
        assert!(empty.overlay().is_none());
    }

    #[test]
    fn only_a_killing_impact_reaches_the_next_fall() {
        let mut pending = super::KillingImpacts::default();
        pending.record(2, false, Some(11), Vec3::X);
        assert!(pending.take(2).is_none());
        pending.record(2, true, Some(6), -Vec3::Y);
        pending.record(2, true, Some(1), Vec3::X);
        assert_eq!(pending.take(2), Some((6, -Vec3::Y)));
        assert!(pending.take(2).is_none());
        pending.record(2, true, None, Vec3::X);
        assert!(pending.take(2).is_none());
    }

    #[test]
    fn death_releases_every_attacker_but_keeps_other_fights() {
        let mut c = super::Combat::new();
        c.rivals.extend([(11, (2, None)), (22, (1, None)), (33, (2, Some(99))), (44, (5, Some(100)))]);
        let mut state = ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 20.0, max_health: 20.0, clip: Clip::Run, anim_t: 0.0, dead: false, fall: 0.0 };
        c.apply_npc_damage(22, 2, &mut state, 1.0, 40.0, false);
        assert_eq!((state.health, state.max_health, state.dead), (1.0, 40.0, false));
        assert!(c.fighting(11) && c.fighting(22));
        c.npc_blocking.extend([11, 22, 33, 44]);
        c.apply_npc_damage(22, 2, &mut state, 0.0, 40.0, true);
        assert!(state.dead && state.health == 0.0);
        assert!(!c.fighting(11) && !c.fighting(22) && !c.fighting(33));
        assert_eq!(c.npc_blocking, [44].into_iter().collect());
        assert_eq!(c.rivals.get(&44), Some(&(5, Some(100))));
    }

    #[test]
    fn surviving_hit_identifies_the_actual_attacker() {
        let mut h = NpcHit {trace:None, pellets:1, echo:false, attacker:1, target:2, weapon:None, raw:8.0, shot:false, power:false};
        assert_eq!(h.reaction(67, 45, Vec3::X, false), Some((67,45,[1.,0.,0.])));
        assert_eq!(h.reaction(67, 45, Vec3::X, true), None);
        h.shot=true;
        h.raw=0.0;
        assert_eq!(h.reaction(67, 45, Vec3::X, false), None);
    }

    #[test]
    fn neutral_guard_resumes_dialogue_after_combat() {
        let mut c = super::Combat::new();
        c.arms.hostile.insert(10, None);
        c.peaceful.insert(10);
        assert!(c.may_greet(10, 90.0, true));
        assert!(!c.may_greet(10, -91.0, true));
        assert!(c.may_greet(10, -91.0, false));
        c.rivals.insert(10, (1,None));
        assert!(!c.may_greet(10, 0.0, false));
        c.rivals.clear();
        c.track_player_fight(10);
        assert!(!c.may_greet(10, 0.0, false));
        c.sync_player_fights(|_|false, |_|{});
        assert!(c.may_greet(10, 0.0, false));
    }

    #[test]
    fn idle_enemy_behind_friendly_candidates_gets_measured() {
        let ids = [1,2,3,4,5,6];
        assert_eq!(super::opponent(&ids, 0, |_|false, |&i| i==4), Some(&4));
        for id in ids {
            assert!((0..6).any(|r| super::opponent(&ids,r,|_|false,|&i|i==id)==Some(&id)));
        }
        assert_eq!(super::opponent(&ids, 3, |_|true, |_|true), Some(&1));
        assert_eq!(super::opponent(&ids, 0, |_|true, |&i|i==5), Some(&5));
        assert_eq!(super::opponent(&ids, 0, |_|false, |_|false), None);
        assert_eq!(super::observer_order(0,0).count(),0);
        for id in 0..3 {
            assert_eq!((0..3).filter(|&r| super::observer_order(3,r).take(2).any(|i|i==id)).count(),2);
        }
    }

    use super::*;

    #[test]
    fn impact_measures_shot_before_witnesses_are_selected() {
        let work = |start, all, wait, next| DetectWork { start, all, wait, next };
        // A round with the shot begins, or the one under way ends first: the hits wait.
        assert_eq!(detection_work(false, false, true, false, 50.0, 0.0), work(true, false, true, false));
        assert_eq!(detection_work(true, false, true, false, 50.0, 0.0), work(false, false, true, true));
        // One that has a shot already serves the next shots' hits too.
        assert_eq!(detection_work(true, false, true, false, 50.0, 50.0), work(false, false, true, false));
        assert_eq!(detection_work(true, false, true, false, 0.0, 50.0), work(false, false, true, false));
        // A silent blow between rounds goes by the measures kept.
        assert_eq!(detection_work(false, false, true, false, 0.0, 0.0), work(false, false, false, false));
        assert_eq!(detection_work(false, true, false, false, 50.0, 0.0), work(true, false, false, false));
        // None kept: everyone at once, the shot with them.
        assert_eq!(detection_work(false, false, true, true, 0.0, 0.0), work(true, true, false, false));
        for busy in [false, true] {
            assert_eq!(detection_work(busy, false, true, true, 50.0, 0.0), work(true, true, false, false));
        }
    }

    /// Shots that strike every frame, as an automatic's: rounds still end, and no hit
    /// waits longer than two of them.
    #[test]
    fn a_machine_guns_hits_are_settled_in_time() {
        let (mut left, mut pending, mut current, mut hits, mut oldest) = (0u32, 0.0, 0.0, 0u32, 0u32);
        let mut settled = 0;
        for _ in 0..200 {
            pending = 50.0;
            hits += 1;
            let w = detection_work(left > 0, false, true, false, pending, current);
            if w.start {
                (left, current, pending) = (5, pending, 0.0);
            }
            assert!(!w.all && w.wait);
            left -= 1;
            if left == 0 && !w.next {
                (hits, oldest) = (0, 0);
                settled += 1;
            } else {
                oldest += 1;
                assert!(oldest <= 10);
            }
        }
        assert!(settled >= 20 && hits <= 10 && pending > 0.0);
    }

    #[test]
    fn small_target_and_spread_respect_cover() {
        let muzzle = Vec3::Z * GUNMAN_EYE;
        let feet = Vec3::Y * 300.0;
        let small = ShotBody::new(feet, Some((15.0, 46.0)));
        let human = ShotBody::new(feet, None);
        let mut wall = |from: Vec3, to: Vec3| from.lerp(to, 0.9).z > 55.0;
        assert!(shot_point(muzzle, human, 0.0, 0.0, 0.0, &mut wall).is_some());
        assert!(shot_point(muzzle, small, 0.0, 0.0, 0.0, &mut wall).is_none());
        let hit = shot_point(muzzle, small, 0.0, 0.0, 0.0, &mut |_, _| true).unwrap();
        assert!(hit.distance(small.aim()) < 0.001);
        let mut narrow_gap = |_: Vec3, to: Vec3| to.distance(small.aim()) < 0.1;
        assert!(narrow_gap(muzzle, small.aim()));
        assert!(shot_point(muzzle, small, 1.0, 0.75, 0.25, &mut |_, _| true).is_some());
        assert!(shot_point(muzzle, small, 1.0, 0.75, 0.25, &mut narrow_gap).is_none());
    }

    #[test]
    fn npc_spread_covers_both_axes_without_an_extra_random_draw() {
        let mut quadrants = [0; 4];
        for high in 0..=u16::MAX {
            let (r, a) = spread_sample((u32::from(high) << 16) | 0x8000);
            assert!((0.0..1.0).contains(&r) && (0.0..1.0).contains(&a));
            let [x, _, z] = fnv_combat::spread::spread_dir([0.0, 1.0, 0.0], 10.0, r, a);
            quadrants[usize::from(x < 0.0) + 2 * usize::from(z < 0.0)] += 1;
        }
        assert!(quadrants.iter().all(|n| (16383..=16385).contains(n)), "{quadrants:?}");
        assert_eq!(spread_sample(0), (0.0, 0.0));
        let (r, a) = spread_sample(u32::MAX);
        assert!(r > 0.999 && a > 0.999);
    }

    #[test]
    fn traced_shots_hit_by_their_cone() {
        let (muzzle, feet) = (Vec3::new(0.0, 0.0, 110.0), Vec3::new(0.0, 1000.0, 0.0));
        assert!(shot_hits(muzzle, feet, 0.0, 0.3, 0.7));
        // A shot at the shin is the leg's: the leg runs thigh, calf, foot.
        let names: Vec<String> = ["Bip01", "Bip01 NonAccum", "Bip01 Pelvis", "Bip01 Spine", "Bip01 Neck", "Bip01 Head", "Bip01 R Thigh", "Bip01 R Calf", "Bip01 R Foot"].iter().map(|s| s.to_string()).collect();
        let parents = vec![None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(2), Some(6), Some(7)];
        let at = [Vec3::ZERO, Vec3::ZERO, Vec3::new(0.0, 0.0, 70.0), Vec3::new(0.0, 0.0, 85.0), Vec3::new(0.0, 0.0, 110.0), Vec3::new(0.0, 0.0, 118.0), Vec3::new(8.0, 0.0, 68.0), Vec3::new(8.0, 0.0, 38.0), Vec3::new(8.0, 0.0, 6.0)];
        let part = |bone: usize, head: bool, name: &str| crate::vats::Part { bone, mult: 1.0, head, name: name.into(), to_hit: 50.0, size: 1.0, aim: None };
        let parts = [part(5, true, "Head"), part(2, false, "Torso"), part(6, false, "Right Leg")];
        let from = |z: f32| part_struck(&parents, &names, &at, &parts, 128.0, Vec3::new(8.0, -300.0, z), Vec3::Y);
        assert_eq!(from(25.0), Some(2), "shin");
        assert_eq!(from(90.0), Some(1), "chest");
        assert_eq!(part_struck(&parents, &names, &at, &parts, 128.0, Vec3::new(0.0, -300.0, 118.0), Vec3::Y), Some(0), "head");
        assert_eq!(part_struck(&parents, &names, &at, &parts, 128.0, Vec3::new(60.0, -300.0, 25.0), Vec3::Y), None, "beside");
        // A shot's point picks the player's part: facing +y (yaw 90 degrees) the right is +x.
        let yaw = std::f32::consts::FRAC_PI_2;
        let at = |x: f32, z: f32| player_hit_condition(Vec3::new(x, 0.0, z), Vec3::ZERO, yaw);
        assert_eq!(at(0.0, 120.0), 25);
        assert_eq!(at(0.0, 80.0), 26);
        assert_eq!(at(-15.0, 80.0), 27);
        assert_eq!(at(15.0, 80.0), 28);
        assert_eq!(at(-5.0, 30.0), 29);
        assert_eq!(at(5.0, 30.0), 30);
        let n = |cone: f32, at: Vec3| (0..400).filter(|k| shot_hits(muzzle, at, cone, (*k as f32 * 0.618).fract(), (*k as f32 * 0.414).fract())).count();
        assert_eq!(n(0.5, feet), 400);
        // A wide cone misses more often far off than near.
        let (near, far) = (n(6.0, Vec3::new(0.0, 300.0, 0.0)), n(6.0, Vec3::new(0.0, 2500.0, 0.0)));
        assert!(near > far && far > 0 && far < 400, "{near} {far}");
    }

    #[test]
    fn a_fighter_turns_at_the_combat_rate_and_the_short_way_round() {
        let fresh = |rot_z| ActorState { pos: Vec3::ZERO, rot_z, health: 20.0, max_health: 20.0, clip: Clip::Run, anim_t: 0.0, dead: false, fall: 0.0 };
        let dt = 1.0 / 30.0;
        // Running east while it faces north: its body follows, it does not jump round.
        let mut s = fresh(0.0);
        walk_around(&mut s, None, Vec2::X * 100.0, dt, CREATURE_SPEED, 0, &mut [None], None, &|_| Some(0.0), &mut |_, _| true);
        assert!((s.rot_z - COMBAT_TURN_NEAR * dt).abs() < 1e-4, "{}", s.rot_z);
        for _ in 0..30 {
            walk_around(&mut s, None, Vec2::X * 100.0, dt, CREATURE_SPEED, 0, &mut [None], None, &|_| Some(0.0), &mut |_, _| true);
        }
        assert!(heading_off(s.rot_z, Vec2::X).abs() < 1e-3);
        // From just west of north to just east of it: over north, not all the way round.
        let mut s = fresh(-0.1);
        assert_eq!(turn_to(&mut s, Vec2::new(0.1f32.sin(), 0.1f32.cos()), None, 1.0), 0.0);
        assert!((s.rot_z - 0.1).abs() < 1e-4);
        // A blow begins inside the strike cone, three times as wide close by.
        assert!(within_strike_angle(1.0, 100.0) && !within_strike_angle(1.0, 200.0) && within_strike_angle(0.6, 200.0));
    }

    #[test]
    fn a_pursuer_goes_around_a_blocker_on_the_side_the_wall_leaves_open() {
        let mut state = ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 20.0, max_health: 20.0, clip: Clip::Run, anim_t: 0.0, dead: false, fall: 0.0 };
        let mover = Body { id: 2, feet: state.pos, radius: 20.0, along: Vec2::ZERO, height: 128.0, movable: true };
        let blocker = Body { id: 4, feet: Vec3::X * 40.0, movable: false, ..mover };
        let mut bodies = [Some(mover), Some(blocker)];
        let moved = walk_around(&mut state, None, Vec2::X * 100.0, 1.0 / 30.0, CREATURE_SPEED, 0, &mut bodies, None, &|_| Some(0.0), &mut |_, to| to.y <= 0.0);
        assert!(moved > 5.0 && state.pos.y < 0.0);
        assert!(state.pos.distance(blocker.feet) >= 40.0);
        assert_eq!(bodies[0].unwrap().feet, state.pos);
    }

    #[test]
    fn stop_combat_releases_only_the_reference_that_lost_its_target() {
        let mut c = Combat::new();
        for r in [10, 11, 12] {
            c.arms.hostile.insert(r, Some(99));
        }
        c.track_player_fight(10);
        c.track_player_fight(11);
        c.npc_blocking.insert(10);
        let mut ended = Vec::new();
        c.sync_player_fights(|r| r == 11, |r| ended.push(r));
        c.sync_player_fights(|r| r == 11, |r| ended.push(r));
        assert_eq!(ended, vec![10]);
        assert!(!c.npc_blocking.contains(&10));
        assert!(c.peaceful.contains(&10));
        assert!(!c.arms.hostile.contains_key(&10));
        assert_eq!(c.arms.hostile[&11], Some(99));
        assert_eq!(c.arms.hostile[&12], Some(99));
    }

    #[test]
    fn spawn_reuse_cannot_inherit_a_pursuit_or_target() {
        let mut c = Combat::new();
        c.chases.entry(3).or_default();
        c.aim.insert(3, 0.1);
        c.aim.insert(4, 0.4);
        c.begin_flight(10);
        c.begin_flight(11);
        c.target = Some(3);
        c.rivals.insert(10, (4, None));
        c.rivals.insert(11, (3, None));
        c.rivals.insert(12, (4, None));
        c.forget_spawn(10, 3);
        assert!(c.chases.is_empty() && c.target.is_none());
        assert_eq!(c.aim, HashMap::from([(4, 0.4)]));
        assert_eq!(c.fleeing, HashMap::from([(11, false)]));
        assert_eq!(c.rivals, HashMap::from([(12, (4, None))]));
    }

    #[test]
    fn ending_one_flight_preserves_other_actors_and_cower_state() {
        let mut combat = Combat::new();
        assert!(combat.begin_flight(10) && combat.begin_flight(11));
        combat.fleeing.insert(11, true);
        assert!(!combat.begin_flight(11));
        combat.chases.entry(3).or_default();
        combat.chases.entry(4).or_default();
        combat.sync_flights(|r| r == 11, |r| { assert_eq!(r, 10); Some(3) });
        assert!(!combat.fleeing.contains_key(&10));
        assert_eq!(combat.fleeing.get(&11), Some(&true));
        assert!(!combat.chases.contains_key(&3) && combat.chases.contains_key(&4));
        assert!(combat.begin_flight(10));
        // Whom it runs from is forgotten with the flight.
        combat.flee_from.extend([(10, 7), (11, 8)]);
        combat.sync_flights(|r| r == 11, |_| None);
        assert_eq!(combat.flee_from, HashMap::from([(11, 8)]));
    }

    #[test]
    #[ignore = "requires NVV_COOKED actors"]
    fn one_told_to_fight_goes_for_the_player_it_does_not_see_and_searches_there() {
        let root = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").unwrap());
        let mut a = ActorSet::headless(&root).unwrap();
        let i = a.placed.iter().position(|p| p.form_id == 0x10588e).unwrap();
        let (dog, place) = (a.placed[i].form_id, a.placed[i].place);
        a.hidden = (0..a.placed.len()).filter(|&k| k != i).collect();
        a.states[i].pos = Vec3::ZERO;
        a.states[i].rot_z = 0.0;
        let mut c = Combat::new();
        c.rules_decide = true;
        c.detect_live = true;
        // Noticed only: the player is behind it.
        c.detect.insert(dog, 1);
        let nav = NavWorld::new(&root);
        let tick = |c: &mut Combat, a: &mut ActorSet, feet: Vec3| {
            c.update(a, place, feet + Vec3::Z * 110.0, Vec3::Y, feet, None, 0.05,
                &|_, _| Some(0.0), Some(&nav), &mut |_, _| true, &mut |_, _| true).gave_up
        };
        let behind = -Vec3::Y * 700.0;
        tick(&mut c, &mut a, behind);
        assert_eq!(a.states[i].pos, Vec3::ZERO, "not in a fight: it minds its own business");
        c.track_player_fight(dog);
        for _ in 0..20 { tick(&mut c, &mut a, behind); }
        assert!(a.states[i].pos.y < -50.0, "it goes there: {:?}", a.states[i].pos);
        // It knows where the player is for KNOWN_FOR seconds, seen or not: it follows.
        let aside = behind + Vec3::X * 900.0;
        for _ in 0..170 { assert!(tick(&mut c, &mut a, aside).is_empty()); }
        let near = |p: Vec3, q: Vec3| (p - q).truncate().length() < 250.0;
        assert!(near(a.states[i].pos, aside), "it follows: {:?}", a.states[i].pos);
        // The player slips away unseen after that: it stays about the place it knew, and at
        // SEARCH seconds says, once, that it searches.
        while c.lost[&i].1 < super::KNOWN_FOR { tick(&mut c, &mut a, aside); }
        let mut gave_up = 0;
        for _ in 0..200 {
            gave_up += tick(&mut c, &mut a, Vec3::Y * 3000.0).len();
            if gave_up > 0 { break; }
        }
        assert_eq!(gave_up, 1);
        let at = a.states[i].pos;
        assert!(near(at, aside), "{at:?}");
        tick(&mut c, &mut a, Vec3::Y * 3000.0);
        assert_eq!(a.states[i].pos, at, "the search takes it from there");
    }

    #[test]
    fn a_lunge_ends_at_its_targets_body_and_never_goes_round_it() {
        let mut s = ActorState { pos: Vec3::new(3.0, 90.0, 0.0), rot_z: 0.0, health: 20.0, max_health: 20.0, clip: Clip::Run, anim_t: 0.0, dead: false, fall: 0.0 };
        let biter = Body { id: 2, feet: s.pos, radius: 20.0, along: Vec2::new(0.0, 30.0), height: 60.0, movable: true };
        let target = Body { id: 0x14, feet: Vec3::ZERO, radius: 20.0, along: Vec2::ZERO, height: 128.0, movable: false };
        let mut bodies = [Some(biter), Some(target)];
        let side = s.pos.truncate().normalize();
        for _ in 0..90 {
            let way = -s.pos.truncate();
            super::lunge(&mut s, way, 1.0 / 30.0, 400.0, 0, &mut bodies, None, &|_| Some(0.0), &mut |_, _| true);
        }
        assert!(s.pos.truncate().length() >= 38.0, "not into it: {:?}", s.pos);
        assert!(s.pos.truncate().normalize().dot(side) > 0.99, "not round it: {:?}", s.pos);
    }

    /// Four Goodsprings geckos after the player on the real ground, the player standing,
    /// circling, running off and up out of reach: how they go about it.
    #[test]
    #[ignore = "requires NVV_COOKED actors"]
    fn a_pack_hunts_the_player_without_skating_or_milling() {
        let root = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").unwrap());
        for (case, name) in ["stands", "circles", "runs", "above"].into_iter().enumerate() {
            let mut a = ActorSet::headless(&root).unwrap();
            let pack: Vec<usize> = [0x164a37, 0x164a39, 0x159627, 0x16518d].iter().filter_map(|r| a.placed.iter().position(|p| p.form_id == *r)).collect();
            assert!(pack.len() >= 3, "{pack:?}");
            let place = a.placed[pack[0]].place;
            a.hidden = (0..a.placed.len()).filter(|k| !pack.contains(k)).collect();
            for &i in &pack {
                let model = a.placed[i].model.clone();
                assert!(a.headless_model(&model));
            }
            let mut nav = NavWorld::new(&root);
            nav.sync = true;
            let home = a.states[pack[0]].pos;
            nav.update(place, home, &|_| {});
            let centre = nav.footing(home + Vec3::new(500.0, 300.0, 40.0), 600.0).expect("ground by the den");
            let mut c = Combat::new();
            c.creature_catalogue = Catalogue::load(&root);
            c.rules_decide = true;
            c.detect_live = true;
            for (k, &i) in pack.iter().enumerate() {
                let turn = k as f32 * 1.6;
                a.states[i].pos = nav.footing(centre + Vec3::new(turn.cos() * 700.0, turn.sin() * 700.0, 40.0), 500.0).unwrap_or(centre);
                let r = a.placed[i].form_id;
                c.natural_attacks.insert(r, NaturalAttack { damage: 5.0, reach: 110.0, power_chance: 0.1 });
                c.track_player_fight(r);
            }
            let mut feet = centre;
            let (mut bites, mut moving, mut flips, mut frames) = (0, 0usize, 0usize, 0usize);
            let (mut run, mut aside) = (0.0f32, 0.0f32);
            let mut clip = vec![(Clip::Idle, 0usize); pack.len()];
            for frame in 0..600usize {
                let t = frame as f32 / 30.0;
                let want = match name {
                    "circles" => centre + Vec3::new((t * 1.2).cos() * 160.0, (t * 1.2).sin() * 160.0, 0.0),
                    "runs" => feet + Vec3::new((t * 0.4).cos(), (t * 0.4).sin(), 0.0) * (300.0 / 30.0),
                    _ => centre,
                };
                if let Some(z) = nav.height_at(want + Vec3::Z * 60.0) { feet = want.with_z(z); }
                let at = if case == 3 { feet + Vec3::Z * 160.0 } else { feet };
                let before: Vec<Vec3> = pack.iter().map(|&i| a.states[i].pos).collect();
                for &i in &pack { c.detect.insert(a.placed[i].form_id, 2); }
                bites += c.update(&mut a, place, at + Vec3::Z * 110.0, Vec3::Y, at, None, 1.0 / 30.0,
                    &|_, _| Some(centre.z), Some(&nav), &mut |_, _| true, &mut |_, _| true).bites.len();
                c.health = 100.0;
                for (k, &i) in pack.iter().enumerate() {
                    let s = &a.states[i];
                    let d = (s.pos - before[k]).truncate();
                    frames += 1;
                    if d.length() > 0.5 && s.clip != Clip::Attack && s.clip != Clip::Idle {
                        moving += 1;
                        run += d.length();
                        let off = heading_off(s.rot_z, d).abs();
                        aside += if off > 0.6 { d.length() } else { 0.0 };
                    }
                    if s.clip != clip[k].0 {
                        flips += usize::from(frame - clip[k].1 < 6);
                        clip[k] = (s.clip, frame);
                    }
                }
            }
            eprintln!("{name}: {bites} bites, moving {moving} of {frames}, {run:.0} run, {aside:.0} sideways, clip changes under 0.2 s {flips}, paths {:?}", c.paths);
            assert!(aside <= run * 0.12, "{name}: {aside} of {run} sideways");
            assert!(flips <= 24, "{name}: {flips} quick clip changes");
            assert!(if case == 3 { moving < frames / 4 } else { bites >= 25 }, "{name}");
        }
    }

    #[test]
    #[ignore = "requires NVV_COOKED actors"]
    fn a_creature_bites_the_player_it_faces_and_does_not_run_round_them() {
        let root = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").unwrap());
        let mut a = ActorSet::headless(&root).unwrap();
        let i = a.placed.iter().position(|p| p.form_id == 0x10588e).unwrap();
        let (dog, place) = (a.placed[i].form_id, a.placed[i].place);
        a.hidden = (0..a.placed.len()).filter(|&k| k != i).collect();
        let model = a.placed[i].model.clone();
        assert!(a.headless_model(&model), "its model's size");
        a.states[i].pos = Vec3::new(40.0, 400.0, 0.0);
        a.states[i].rot_z = 0.0;
        let mut c = Combat::new();
        c.creature_catalogue = Catalogue::load(&root);
        c.natural_attacks.insert(dog, NaturalAttack { damage: 5.0, reach: 110.0, power_chance: 0.0 });
        c.rules_decide = true;
        c.detect_live = true;
        c.track_player_fight(dog);
        let nav = NavWorld::new(&root);
        let (mut bites, mut turned, mut astray) = (0, 0.0f32, 0);
        for frame in 0..360 {
            let to = -a.states[i].pos.truncate();
            // It sees the player only before it, as the game's detection tells it.
            let off = heading_off(a.states[i].rot_z, to).abs();
            c.detect.insert(dog, if off < 1.2 { 2 } else { 1 });
            let before = a.states[i].rot_z;
            bites += c.update(&mut a, place, Vec3::Z * 110.0, Vec3::Y, Vec3::ZERO, None, 1.0 / 30.0,
                &|_, _| Some(0.0), Some(&nav), &mut |_, _| true, &mut |_, _| true).bites.len();
            if frame > 90 {
                turned += (a.states[i].rot_z - before).abs();
                astray += usize::from(off > 0.7);
            }
        }
        assert!(bites >= 4, "bites {bites}");
        assert!(astray == 0 && turned < 1.5, "facing away in {astray} frames, turned {turned} radians");
    }

    #[test]
    #[ignore = "requires NVV_COOKED actors"]
    fn the_players_shot_stops_at_a_wall() {
        let root = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").unwrap());
        let mut a = ActorSet::headless(&root).unwrap();
        let i = a.placed.iter().position(|p| p.form_id == 0x10588e).unwrap();
        let place = a.placed[i].place;
        a.hidden = (0..a.placed.len()).filter(|&k| k != i).collect();
        a.states[i].pos = Vec3::Y * 500.0;
        let model = a.placed[i].model.clone();
        assert!(a.headless_model(&model), "its model's size");
        let nav = NavWorld::new(&root);
        let at = a.bounds(i).unwrap().0;
        let eye = Vec3::Z * at.z;
        let mut shoot = |wall: f32| {
            let mut c = Combat::new();
            c.rules_decide = true;
            let ev = c.update(&mut a, place, eye, Vec3::Y, Vec3::ZERO, Some(1.0), 0.05, &|_, _| Some(0.0), Some(&nav),
                &mut |from, to| !(from.y < wall && to.y > wall), &mut |_, _| true);
            (ev.struck.len(), ev.misses.len(), c.target.is_some())
        };
        assert_eq!(shoot(f32::MAX), (1, 0, true), "nothing between");
        assert_eq!(shoot(200.0), (0, 1, false), "a wall between: the wall takes it");
        assert_eq!(shoot(505.0), (1, 0, true), "a wall behind it");
    }

    #[test]
    #[ignore = "requires NVV_COOKED actors"]
    fn pursuit_stops_at_a_wall_and_releases_the_pose_after_a_kill() {
        let root = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").unwrap());
        let mut a = ActorSet::headless(&root).unwrap();
        let i = a.placed.iter().position(|p| p.form_id == 0x10588e).unwrap();
        let j = if i == 0 { 1 } else { 0 };
        let (dog, foe) = (a.placed[i].form_id, a.placed[j].form_id);
        let place = a.placed[i].place;
        a.placed[j].place = place;
        a.hidden = (0..a.placed.len()).filter(|&k| k != i && k != j).collect();
        a.states[i].pos = Vec3::ZERO;
        a.states[j].pos = Vec3::Y * 600.0;
        let mut c = Combat::new();
        c.rules_decide = true;
        c.detect_live = true;
        c.rivals.insert(dog, (j, None));
        let nav = NavWorld::new(&root);
        let tick = |c: &mut Combat, a: &mut ActorSet, open: bool| {
            let feet = Vec3::X * 800.0;
            c.update(a, place, feet + Vec3::Z * 110.0, Vec3::Y, feet, None, 0.05,
                &|_, _| Some(0.0), Some(&nav), &mut |_, _| true, &mut |_, _| open)
        };
        tick(&mut c, &mut a, true);
        let at = a.states[i].pos;
        assert!(at.y > 0.0);
        tick(&mut c, &mut a, false);
        assert_eq!(a.states[i].pos, at);
        assert_eq!(a.states[i].clip, Clip::Idle);
        let t = a.states[i].anim_t;
        tick(&mut c, &mut a, false);
        assert!(a.states[i].anim_t > t && c.fighting(dog));
        assert!(c.chases[&i].blocked);
        tick(&mut c, &mut a, true);
        assert_eq!(a.states[i].clip, Clip::Run);
        assert!(a.states[i].pos.y > at.y);
        assert!(!c.chases[&i].blocked);

        a.states[j].pos = a.states[i].pos + Vec3::Y * 100.0;
        for _ in 0..40 {
            if !tick(&mut c, &mut a, true).npc_hits.is_empty() { break; }
        }
        assert!(c.bitten.iter().any(|&(actor, _)| actor == i));
        c.apply_npc_damage(foe, j, &mut a.states[j], 0.0, 20.0, true);
        tick(&mut c, &mut a, true);
        assert_eq!(a.states[i].clip, Clip::Idle);
        assert!(!a.whole(i) && !a.overlay.contains_key(&i));
        assert!(!c.bitten.iter().any(|&(actor, _)| actor == i));

        // Repeat with the rig's keyed strike instead of the legacy bite.
        c.creature_catalogue = Catalogue::load(&root);
        assert!(c.creature_catalogue.rigs.contains_key(&a.placed[i].skeleton));
        c.natural_attacks.insert(dog, NaturalAttack { damage: 10.0, reach: 140.0, power_chance: 0.25 });
        a.states[j].dead = false;
        a.states[j].health = 10.0;
        a.states[j].pos = a.states[i].pos + Vec3::Y * 100.0;
        c.rivals.insert(dog, (j, None));
        let contact = (0..40).find_map(|_| tick(&mut c, &mut a, true).npc_hits.into_iter().next()).unwrap();
        assert_eq!((contact.attacker, contact.target), (i, j));
        assert!(a.whole(i));
        c.apply_npc_damage(foe, j, &mut a.states[j], 0.0, 10.0, true);
        for _ in 0..3 {
            assert!(tick(&mut c, &mut a, true).npc_hits.is_empty());
            assert!(!a.whole(i) && !a.overlay.contains_key(&i));
            assert_eq!(a.states[i].clip, Clip::Idle);
        }
        assert!(a.states[i].anim_t > 0.1);
        assert!(!c.creature_swings.contains_key(&dog));
        assert!(!c.chases.contains_key(&i));
    }


    #[test]
    fn stopped_gait_ticks_idle_and_pause_preserves_the_pose() {
        let mut s = ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 20.0, max_health: 20.0,
            clip: Clip::Walk, anim_t: 0.25, dead: false, fall: 0.0 };
        assert_eq!(gait_time(&mut s, Clip::Walk, 0.0, 100.0, 0.0), 0.0);
        assert_eq!((s.clip, s.anim_t), (Clip::Walk, 0.25));
        assert_eq!(gait_time(&mut s, Clip::Walk, 0.0, 100.0, 0.1), 0.1);
        assert_eq!((s.clip, s.anim_t), (Clip::Idle, 0.0));
        s.anim_t = 0.5;
        assert_eq!(gait_time(&mut s, Clip::Walk, 0.0, 100.0, 0.1), 0.1);
        assert_eq!(s.anim_t, 0.5);
        assert_eq!(gait_time(&mut s, Clip::Walk, 5.0, 100.0, 0.1), 0.05);
        assert_eq!((s.clip, s.anim_t), (Clip::Walk, 0.0));
    }

    #[test]
    fn ordinary_steps_check_solids_even_without_neighbours() {
        for tracked in [true, false] {
            let mut s = ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 20.0, max_health: 20.0, clip: Clip::Run, anim_t: 0.0, dead: false, fall: 0.0 };
            let mut bodies = [tracked.then_some(Body { id: 2, feet: s.pos, radius: 20.0, along: Vec2::ZERO, height: 128.0, movable: true })];
            let mut step = |actor: &mut ActorState, open: bool| {
                walk_around(actor, None, Vec2::X * 100.0, 0.1, 200.0, 0, &mut bodies, None, &|_| Some(0.0),
                    &mut |a, b| open || !(a.x < 10.0 && b.x >= 10.0 && a.z > 0.0))
            };
            assert_eq!(step(&mut s, false), 0.0);
            assert_eq!(s.pos, Vec3::ZERO);
            assert_eq!(step(&mut s, true), 20.0);
            assert_eq!(s.pos.x, 20.0);
        }
    }

    #[test]
    fn a_throw_only_releases_at_its_clip_key() {
        let attack = TimedAttack::new(Attack::Throw { min: 550.0, max: 1500.0 }, Some(1.833), 2.467);
        let mut state = WeaponAttack { weapon: 0x000BA0F3, elapsed: -0.3, power: false };
        assert!(!state.step(1.65, attack));
        assert!(state.step(0.50, attack));
        assert!(!state.step(0.90, attack));
    }

    #[test]
    fn an_old_cook_without_a_contact_key_still_attacks() {
        let attack = TimedAttack::new(Attack::Melee { reach: 100.0 }, None, 0.6);
        let mut state = WeaponAttack { weapon: 0x00004326, elapsed: 0.0, power: false };
        assert!(!state.step(0.2, attack));
        assert!(state.step(0.2, attack));
        assert!(!state.step(0.2, attack));
    }
}
