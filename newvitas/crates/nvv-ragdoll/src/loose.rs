//! Loose objects in motion: one held by the player, dropped or thrown, falling and coming
//! to rest. Each is one dynamic body of its model's own collision ([`BodyShape`]; the
//! model's bounds as a box without it) in a small rapier world of its own (metres, 70 game units a metre), against the ground triangles around it; at rest it
//! leaves the world and its pose is kept by the caller. Nothing here moves while nothing
//! is held or falling.
//!
//! The hold follows NVForever's `fnv_phys::grab` (docs/spec-notes/grab.md §3, every value
//! [hypothesis] there): before each fixed step the held body's velocity is set so its
//! grip point closes [`HoldParams::stiffness`] of the gap a second, no faster than
//! [`HoldParams::max_speed`], with the step's fall given back and the change of velocity
//! bounded by [`HoldParams::max_force`] over the mass; its spin dies away to
//! [`HoldParams::spin_kept`] a second. It stays a dynamic body, so walls and floors stop
//! it. A long frame takes at most [`MAX_STEPS`] steps, so a dropped frame never flings it.
//!
//! Objects meet one another: those in motion collide with each other, and with the boxes of
//! the objects lying near them ([`LooseWorld::set_statics`]: the heavy ones and those the
//! game shows and hides stand fast; the light ones the caller wakes when one in motion
//! reaches them).

use crate::{hold_back, places, K};
use glam::{Mat4, Quat, Vec3};
use nvv_cooked::loose::{BodyShape, Part};
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

const STEP: f32 = 1.0 / 60.0;
/// No further step begins in a frame that spent this long stepping, milliseconds: the things
/// fall a little slower for that frame. Late frames owed more steps, which made them later
/// still: cans kicked down a hill held frames of 60 to 97 ms (device, 2026-12-24) [design].
const STEP_BUDGET_MS: f32 = 7.0;
/// A step that took this long, milliseconds, makes the next frames take one step of two ticks
/// where they owe two, until such a one takes less than [`LIGHT_MS`]: five cans on a cave's
/// floor took two of 5 to 7 ms a frame (device, 2026-12-24) [design, as the corpses' `MAX_H`].
/// Not with one in the hand, whose pull is reckoned by the tick.
const DEAR_MS: f32 = 3.0;
const LIGHT_MS: f32 = 1.5;
/// Normal step budget. One extra tick is allowed for a missed 30 Hz frame.
pub const MAX_STEPS: usize = 3;

/// So many after `dt` seconds: up to three 30 Hz frames are caught up, a longer hitch is cut.
fn step_limit(dt: f32) -> usize {
    if dt <= STEP * 7.0 { 6 } else { MAX_STEPS }
}
/// Objects moving at once; the slowest one not held comes to rest where it is to make room.
pub const MAX_MOVING: usize = 10;
/// Models whose collision is kept built.
const MAX_BUILT: usize = 96;
/// Settled: asleep, or for [`REST_TIME`] seconds within this of where it was (game units,
/// radians), or moving for [`MAX_SECONDS`] after it was let go. The original judges rest by
/// the way from a kept pose too, not by the speed of the moment, so a thing that trembles in
/// place rests: hkRigidMotionUtilCheckDeactivation (called at @fnv 0x00d29bf0,
/// hkprigidmotionutil), m_fDeactivationReferenceDistance 0.02 m (@fnv 0x00c90b80,
/// hkpworldcinfo) and its rotation bound 0.1305.
pub const REST_WAY: f32 = 1.4;
pub const REST_TURN: f32 = 0.1305;
pub const REST_TIME: f32 = 0.4;
pub const MAX_SECONDS: f32 = 8.0;
const LINEAR_DAMPING: f32 = 0.05;
const ANGULAR_DAMPING: f32 = 0.3;
/// One that moves and in this many seconds got no farther than this many game units is slowed
/// by so much more a second each time in a row [design]. The original's solver settles a heap on
/// a plate; rapier's small things in one another's way tremble there without end (a corn cob on
/// a plate in 000FE889: 20 s at 100 units a second, and every rest knocked on again by the next).
const CALM_TIME: f32 = 0.5;
const CALM_WAY: f32 = 3.0;
const CALM_DAMPING: f32 = 3.0;
/// After so many times it knocks no neighbour on; after so many it lies where it is.
const CALM_KNOCK: u8 = 2;
const CALM_REST: u8 = 5;
/// Let go when the grip point stays this far from where it is wanted (caught on
/// something), game units [NVForever grab.md §3: 90], for [`DROP_AFTER`] seconds [design:
/// a quick swipe of the finger moves the target farther than that for a frame or two].
pub const DROP_GAP: f32 = 90.0;
pub const DROP_AFTER: f32 = 0.25;
/// An object may come to rest once its farthest point moves slower than this (game units a
/// second) for half a second: NVForever's `PLACED_SLEEP_SPEED` (fnv-phys world.rs, its issue
/// 2663). rapier rocks a thing that lies across two triangles meeting at a small angle
/// between two tilts at 10-27 units a second for ever; its own threshold is 7.
pub const SLEEP_SPEED: f32 = 21.0;
/// How far outside its surface the original keeps contacts with fixed collision: the 0.1
/// Havok units of a triangle mesh's radius.
const GROUND_SHELL: f32 = 0.7;
/// Nothing this heavy or heavier gives way to somebody walking into it, kg
/// (bhkCharacterController::objectInteractionCallback @fnv 0x00c6f280, DAT_011b0128).
pub const PUSH_MAX: f32 = 95.0;

/// How many times the impulse that would bring an object of `mass` kg on collision `layer`
/// up to a walker's pace it is given (the same callback): props over half [`PUSH_MAX`] and
/// traps hardly budge, lighter props jump ahead, creatures' bodies (6) not at all.
pub fn push_factor(layer: u8, mass: f32) -> f32 {
    match layer & 0x7f {
        _ if !(mass > 0.0 && mass < PUSH_MAX) => 0.0,
        6 => 0.0,
        10 if mass > PUSH_MAX * 0.5 => 0.1,
        10 => 3.0,
        14 => 0.1,
        _ => 2.0,
    }
}

/// A throw: this impulse (kg × game units a second) over the mass, at most
/// [`THROW_MAX_SPEED`] [NVForever grab.md §3: 2500, 600].
pub const THROW_IMPULSE: f32 = 2500.0;
pub const THROW_MAX_SPEED: f32 = 600.0;

/// How a held body follows its target [NVForever `fnv_phys::grab::HoldParams`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoldParams {
    pub stiffness: f32,
    pub max_speed: f32,
    pub max_force: f32,
    pub spin_kept: f32,
}

impl Default for HoldParams {
    fn default() -> Self {
        HoldParams { stiffness: 12.0, max_speed: 700.0, max_force: 100_000.0, spin_kept: 0.05 }
    }
}

struct Moving {
    body: RigidBodyHandle,
    /// The box's centre in the object's frame (model units, scale applied), and the scale.
    centre: Vec3,
    scale: f32,
    /// Its mass, kg (the model's, not the box's volume's).
    mass: f32,
    /// Its collision layer.
    layer: u8,
    age: f32,
    still: f32,
    /// The pose the way is measured from ([`REST_WAY`]).
    kept: (Vec3, Quat),
    held: bool,
    wind: bool,
    /// Whether it was looked at for lying sunk in its floor ([`LooseWorld::seat`]).
    seated: bool,
    /// Where it was [`CALM_TIME`] ago, the time since, and how often in a row it had got nowhere.
    mark: Vec3,
    marked: f32,
    calm: u8,
}

impl Moving {
    /// Set going by somebody: no longer slowed for getting nowhere ([`CALM_TIME`]).
    fn stir(&mut self, b: &mut RigidBody) {
        if self.calm > 0 {
            b.set_linear_damping(LINEAR_DAMPING);
            b.set_angular_damping(ANGULAR_DAMPING);
        }
        (self.mark, self.marked, self.calm) = (back(b.position().translation), 0.0, 0);
    }
}

struct Grip {
    id: u32,
    /// The grip point in the body's frame, metres.
    local: Vector,
    mass: f32,
    target: Vec3,
    params: HoldParams,
    /// Seconds the grip point has been farther than [`DROP_GAP`] from its target.
    far: f32,
}

/// A loose object as the physics takes it: its world matrix (game units, uniform scale),
/// its box's centre in its own frame (model units) and half sizes, its weight (kg), and its
/// model's own collision, if cooked (`key` names the model: its shape is built once).
#[derive(Clone, Debug)]
pub struct Form {
    pub id: u32,
    pub pose: Mat4,
    pub centre: Vec3,
    pub half: Vec3,
    pub mass: f32,
    /// A ball of this radius the wind rolls (a tumbleweed).
    pub radius: Option<f32>,
    pub shape: Option<(u32, Arc<BodyShape>)>,
}

/// The pieces of one model's collision at one scale, about its box's centre (metres), with
/// their volumes.
type Pieces = Arc<Vec<(Pose, SharedShape, f32)>>;

/// Builds the pieces of `f` (see [`Pieces`]); none of its own: its box.
fn pieces(f: &Form, scale: f32) -> Vec<(Pose, SharedShape, f32)> {
    let at = |p: &[f32; 3]| v((Vec3::from(*p) - f.centre) * scale);
    let mut out = Vec::new();
    if let Some(r) = f.radius.filter(|r| *r > 0.0) {
        out.push((Pose::IDENTITY, SharedShape::ball(r * scale * K)));
    } else if let Some((_, s)) = &f.shape {
        for p in &s.parts {
            out.extend(match p {
                Part::Ball { at: c, radius } => Some((Pose::from_parts(at(c), Rotation::IDENTITY), SharedShape::ball(radius * scale * K))),
                Part::Capsule { a, b, radius } => Some((Pose::IDENTITY, SharedShape::capsule(at(a), at(b), radius * scale * K))),
                Part::Hull(points) => crate::hull::convex_hull(&points.iter().map(at).collect::<Vec<_>>()).map(|h| (Pose::IDENTITY, h)),
            });
        }
    }
    if out.is_empty() {
        let hh = (f.half * scale).max(Vec3::splat(0.5)) * K;
        out.push((Pose::IDENTITY, SharedShape::cuboid(hh.x, hh.y, hh.z)));
    }
    out.into_iter()
        .map(|(p, s)| {
            let vol = s.mass_properties(1.0).mass();
            (p, s, if vol.is_finite() { vol.max(1e-9) } else { 1e-9 })
        })
        .collect()
}

/// The loose objects in motion.
pub struct LooseWorld {
    /// How calm those were that came to rest while others moved on: one the rest of its heap
    /// knocks again goes on from there. Forgotten once all lie still.
    calmed: HashMap<u32, u8>,
    /// The most objects in motion at once.
    max: usize,
    w: PhysicsWorld,
    moving: HashMap<u32, Moving>,
    /// The boxes of objects lying near those in motion, by object.
    statics: HashMap<u32, (Vec<ColliderHandle>, Mat4)>,
    /// Shapes built, by model and scale.
    built: HashMap<(u32, u32), Pieces>,
    /// The ground's collider and the points it was gathered around.
    ground: Option<(ColliderHandle, Vec<Vec3>)>,
    grip: Option<Grip>,
    acc: f32,
    /// Steps are dear just now: two ticks at once ([`DEAR_MS`]).
    dear: bool,
}

impl Default for LooseWorld {
    fn default() -> Self {
        Self::new()
    }
}

fn v(p: Vec3) -> Vector {
    Vector::new(p.x * K, p.y * K, p.z * K)
}

fn back(p: Vector) -> Vec3 {
    Vec3::new(p.x / K, p.y / K, p.z / K)
}

/// A piece of `f`'s collision at `pose` with its friction, bounce and contact shell.
fn dress(f: &Form, scale: f32, pose: Pose, shape: &SharedShape) -> ColliderBuilder {
    let (friction, restitution, shell) = f.shape.as_ref().filter(|_| f.radius.is_none()).map_or((0.7, 0.1, 0.0), |s| (s.1.friction, s.1.restitution, s.1.shell));
    ColliderBuilder::new(shape.clone()).position(pose).friction(friction).restitution(restitution).contact_skin(shell * scale * K)
}

/// Ground ready to be laid under those in motion.
pub struct Ground {
    mesh: Option<SharedShape>,
    centres: Vec<Vec3>,
}

impl Ground {
    /// Of the triangles `tris` (game units) gathered around `centres`: 10 to 30 ms of the Vita's
    /// time, so for a worker.
    pub fn new(tris: &[[Vec3; 3]], centres: Vec<Vec3>) -> Ground {
        // Two centres near one another gather the same triangles: each once, or everything
        // lying on them is held up twice over, at twice the work.
        let mut met = std::collections::HashSet::with_capacity(tris.len());
        let tris: Vec<[Vec3; 3]> = tris.iter().filter(|t| met.insert(t.map(|p| p.to_array().map(f32::to_bits)))).copied().collect();
        let verts: Vec<Vector> = tris.iter().flat_map(|t| t.iter().map(|p| v(*p))).collect();
        let idx: Vec<[u32; 3]> = (0..tris.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        Ground { mesh: if idx.is_empty() { None } else { SharedShape::trimesh(verts, idx).ok() }, centres }
    }
}

impl LooseWorld {
    pub fn new() -> LooseWorld {
        let mut w = PhysicsWorld::new();
        w.integration_parameters.dt = STEP;
        w.gravity = Vector::new(0.0, 0.0, -9.81);
        // rapier's 4 solver passes with one of stabilising each are for things a metre across: of
        // 1536 things pushed in 256 rooms 19 were pressed out through a shelf or a floor and 5 never
        // lay still, with these 5 and 1 (nvv-game's loose_saloon.rs, 2026-12-23). What lies sunk in
        // another comes out of it gently.
        w.integration_parameters.num_solver_iterations = 6;
        w.integration_parameters.num_internal_stabilization_iterations = 4;
        w.integration_parameters.normalized_max_corrective_velocity = 0.5;
        // ([`hold_back`] instead.)
        w.integration_parameters.max_ccd_substeps = 0;
        LooseWorld { calmed: HashMap::new(), max: MAX_MOVING, w, moving: HashMap::new(), statics: HashMap::new(), built: HashMap::new(), ground: None, grip: None, acc: 0.0, dear: false }
    }

    /// A world for more objects in motion at once (the gore of an exploded body).
    pub fn with_max(max: usize) -> LooseWorld {
        LooseWorld { max: max.max(1), ..LooseWorld::new() }
    }

    /// Sets object `id` turning at `w` radians a second about the world's axes.
    pub fn spin(&mut self, id: u32, w: Vec3) {
        let Some(m) = self.moving.get(&id) else { return };
        if let Some(b) = self.w.bodies.get_mut(m.body) {
            if w.is_finite() {
                b.set_angvel(Vector::new(w.x, w.y, w.z), true);
            }
        }
    }

    /// Whether object `id` is moving here.
    pub fn has(&self, id: u32) -> bool {
        self.moving.contains_key(&id)
    }

    /// The objects moving here.
    pub fn ids(&self) -> Vec<u32> {
        self.moving.keys().copied().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.moving.is_empty()
    }

    /// Puts object `id` in motion from its world matrix `pose` (game units, uniform scale),
    /// as a box of `half` sizes about `centre` (model units) of `mass` kg (at least 0.5).
    pub fn wake(&mut self, id: u32, pose: Mat4, centre: Vec3, half: Vec3, mass: f32) -> bool {
        self.wake_as(&Form { id, pose, centre, half, mass, radius: None, shape: None })
    }

    /// The pieces `f` collides with, built once a model and scale.
    fn pieces_of(&mut self, f: &Form, scale: f32) -> Pieces {
        let Some(key) = f.shape.as_ref().filter(|_| f.radius.is_none()).map(|s| (s.0, scale.to_bits())) else {
            return Arc::new(pieces(f, scale));
        };
        if self.built.len() >= MAX_BUILT && !self.built.contains_key(&key) {
            self.built.clear();
        }
        self.built.entry(key).or_insert_with(|| Arc::new(pieces(f, scale))).clone()
    }

    /// Puts object `f` in motion where it lies.
    pub fn wake_as(&mut self, f: &Form) -> bool {
        if self.moving.contains_key(&f.id) {
            return true;
        }
        // Room: the slowest one not held comes to rest where it is.
        while self.moving.len() >= self.max {
            let Some(old) = self.quietest_free() else { break };
            self.remove(old);
        }
        let (s, q, t) = f.pose.to_scale_rotation_translation();
        let scale = s.x.abs().max(1e-3);
        if !(q.is_finite() && t.is_finite()) {
            return false;
        }
        let c = t + q * (f.centre * scale);
        let calm = self.calmed.remove(&f.id).unwrap_or(0);
        let body = RigidBodyBuilder::dynamic().pose(Pose::from_parts(v(c), Rotation::from_xyzw(q.x, q.y, q.z, q.w))).linear_damping(LINEAR_DAMPING + CALM_DAMPING * calm as f32).angular_damping(ANGULAR_DAMPING + CALM_DAMPING * calm as f32).build();
        let h = self.w.insert_body(body);
        // rapier counts a step as still while half the farthest point's way is under the
        // threshold (fnv-phys `PhysWorld::insert_ref`).
        if f.radius.is_none() {
            if let Some(b) = self.w.bodies.get_mut(h) {
                b.activation_mut().normalized_linear_threshold = SLEEP_SPEED * K * 0.5;
            }
        }
        // The model's mass, not the shape's volume's, shared out by volume.
        let mass = if f.mass.is_finite() { f.mass.max(0.5) } else { 1.0 };
        let parts = self.pieces_of(f, scale);
        let volume: f32 = parts.iter().map(|p| p.2).sum();
        // Those in motion meet the ground and the objects lying about (group 2) and one
        // another (group 1).
        for (pose, shape, vol) in parts.iter() {
            let col = dress(f, scale, *pose, shape).mass(mass * vol / volume).collision_groups(InteractionGroups::new(Group::GROUP_1, Group::GROUP_1 | Group::GROUP_2, InteractionTestMode::And));
            self.w.insert_collider(col.build(), Some(h));
        }
        self.moving.insert(f.id, Moving { body: h, centre: f.centre, scale, mass, layer: f.shape.as_ref().map_or(4, |s| s.1.layer), age: 0.0, still: 0.0, kept: (c, q), wind: f.radius.is_some(), held: false, seated: false, mark: c, marked: 0.0, calm });
        true
    }

    /// How fast object `id` moves, its turning at its box's edge with it (game units a
    /// second), while it moves here.
    pub fn speed(&self, id: u32) -> Option<f32> {
        let b = self.w.bodies.get(self.moving.get(&id)?.body)?;
        if b.is_sleeping() {
            return Some(0.0);
        }
        let reach = b.colliders().iter().filter_map(|c| Some(self.w.colliders.get(*c)?.shape().compute_local_bounding_sphere())).map(|s| s.center.length() + s.radius).fold(0.0, f32::max);
        Some((b.linvel().length() + b.angvel().length() * reach) / K)
    }

    /// The moving object not held that is slowest: the one [`LooseWorld::wake_as`] takes out
    /// to make room, for the caller to keep its pose first.
    pub fn quietest_free(&self) -> Option<u32> {
        self.moving.iter().filter(|(_, m)| !m.held).filter_map(|(k, _)| Some((*k, self.speed(*k)?))).min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))).map(|(k, _)| k)
    }

    /// Somebody walking at `vel` against moving object `id`, touching it at `at` (game units),
    /// `into` leading into it: an impulse there for nine tenths of the speed they close at,
    /// times [`push_factor`], and none once it goes ahead of them
    /// (hkpCharacterProxy::applySurfaceInteractions @fnv 0x00cacf80). Its bound, the
    /// character's strength, is not known and not kept. Returns whether it was pushed.
    pub fn push(&mut self, id: u32, at: Vec3, into: Vec3, vel: Vec3) -> bool {
        let Some(m) = self.moving.get_mut(&id).filter(|m| !m.held) else { return false };
        let factor = push_factor(m.layer, m.mass);
        let n = into.normalize_or_zero();
        if factor <= 0.0 || n == Vec3::ZERO || !(at.is_finite() && vel.is_finite()) {
            return false;
        }
        let Some(b) = self.w.bodies.get_mut(m.body) else { return false };
        let (p, n) = (v(at), Vector::new(n.x, n.y, n.z));
        let closing = vel.dot(into.normalize_or_zero()) * K - b.velocity_at_point(p).dot(n);
        if closing <= 0.0 {
            return false;
        }
        let props = b.mass_properties();
        let arm = (p - props.world_com).cross(n);
        let give = (props.effective_world_inv_inertia * arm).dot(arm) + props.effective_inv_mass.x;
        let impulse = 0.9 * closing / give * factor;
        if !(give > 0.0 && impulse.is_finite()) {
            return false;
        }
        b.apply_impulse_at_point(n * impulse, p, true);
        m.age = 0.0;
        m.stir(b);
        true
    }

    /// Something striking moving object `id`: its speed along the push (game units
    /// a second) is brought up to `vel`'s, and it rises at least at `vel.z` (a kick).
    pub fn shove(&mut self, id: u32, vel: Vec3) {
        let Some(m) = self.moving.get_mut(&id) else { return };
        if m.held || !vel.is_finite() {
            return;
        }
        m.still = 0.0;
        m.age = 0.0;
        let Some(b) = self.w.bodies.get_mut(m.body) else { return };
        let mut now = back(b.linvel());
        let h = Vec3::new(vel.x, vel.y, 0.0);
        let dir = h.normalize_or_zero();
        let along = now.dot(dir);
        if along < h.length() {
            now += dir * (h.length() - along);
        }
        if vel.z > 0.0 {
            now.z = now.z.max(vel.z);
        }
        b.set_linvel(v(now), true);
        m.stir(b);
    }

    /// The objects lying still that those in motion run into: these, replacing the last (one
    /// that came back is moved, one no longer named is let go). An object that is in motion
    /// here is not one of them.
    pub fn set_statics(&mut self, lying: &[Form]) {
        let keep: std::collections::HashSet<u32> = lying.iter().filter(|b| !self.moving.contains_key(&b.id)).map(|b| b.id).collect();
        // Moved since (a neighbour came to rest elsewhere): put there anew.
        let stale = |id: &u32, was: &Mat4| !keep.contains(id) || lying.iter().any(|b| b.id == *id && !was.abs_diff_eq(b.pose, 0.05));
        let gone: Vec<u32> = self.statics.iter().filter(|(k, s)| stale(k, &s.1)).map(|(k, _)| *k).collect();
        for k in gone {
            for h in self.statics.remove(&k).into_iter().flat_map(|s| s.0) {
                self.w.remove_collider(h);
            }
        }
        for f in lying.iter().filter(|b| keep.contains(&b.id)) {
            let (s, q, t) = f.pose.to_scale_rotation_translation();
            let scale = s.x.abs().max(1e-3);
            if !(q.is_finite() && t.is_finite()) || self.statics.contains_key(&f.id) {
                continue;
            }
            let at = Pose::from_parts(v(t + q * (f.centre * scale)), Rotation::from_xyzw(q.x, q.y, q.z, q.w));
            let parts = self.pieces_of(f, scale);
            let handles = parts
                .iter()
                .map(|(pose, shape, _)| {
                    let col = dress(f, scale, at * *pose, shape).collision_groups(InteractionGroups::new(Group::GROUP_2, Group::GROUP_1, InteractionTestMode::And));
                    self.w.insert_collider(col.build(), None)
                })
                .collect();
            self.statics.insert(f.id, (handles, f.pose));
        }
    }

    /// The ground the moving objects fall on: triangles (game units) around `centre`,
    /// replacing the last.
    pub fn set_ground(&mut self, tris: &[[Vec3; 3]], centre: Vec3) {
        self.set_ground_around(tris, vec![centre]);
    }

    /// The ground the moving objects fall on: triangles (game units) gathered around each of
    /// `centres` (objects in motion far apart each need their own), replacing the last.
    pub fn set_ground_around(&mut self, tris: &[[Vec3; 3]], centres: Vec<Vec3>) {
        self.set_ground_made(Ground::new(tris, centres));
    }

    /// [`LooseWorld::set_ground_around`], made before (on a worker).
    pub fn set_ground_made(&mut self, ground: Ground) {
        self.drop_ground();
        let Some(mesh) = ground.mesh else { return };
        let g = self.w.insert_collider(ColliderBuilder::new(mesh).friction(0.8).contact_skin(GROUND_SHELL * K).collision_groups(InteractionGroups::new(Group::GROUP_2, Group::GROUP_1, InteractionTestMode::And)).build(), None);
        self.ground = Some((g, ground.centres));
        for m in self.moving.values() {
            self.w.wake_up(m.body, true);
        }
    }

    /// Takes the ground away.
    pub fn drop_ground(&mut self) {
        if let Some((g, _)) = self.ground.take() {
            self.w.remove_collider(g);
        }
    }

    /// Where the ground was gathered around, if any.
    pub fn ground_centre(&self) -> Option<Vec3> {
        self.ground.as_ref().and_then(|g| g.1.first().copied())
    }

    /// Whether the ground was gathered within `reach` of `p`.
    pub fn ground_near(&self, p: Vec3, reach: f32) -> bool {
        self.ground.as_ref().is_some_and(|g| g.1.iter().any(|c| c.distance(p) <= reach))
    }

    /// Holds moving object `id` by the point `at` (game units). Returns its mass.
    pub fn grab(&mut self, id: u32, at: Vec3, params: HoldParams) -> Option<f32> {
        self.release(None);
        let m = self.moving.get_mut(&id)?;
        let body = self.w.bodies.get_mut(m.body)?;
        let mass = m.mass;
        let pose = *body.position();
        let local = pose.rotation.inverse() * (v(at) - pose.translation);
        body.wake_up(true);
        m.held = true;
        m.still = 0.0;
        self.grip = Some(Grip { id, local, mass, target: at, params, far: 0.0 });
        Some(mass)
    }

    /// Where the held object's grip point is wanted now (game units).
    pub fn set_target(&mut self, at: Vec3) {
        if let Some(g) = self.grip.as_mut() {
            if at.is_finite() {
                g.target = at;
            }
        }
    }

    /// The object held, if any.
    pub fn holding(&self) -> Option<u32> {
        self.grip.as_ref().map(|g| g.id)
    }

    /// The held object's grip point now (game units).
    pub fn grip_point(&self) -> Option<Vec3> {
        let g = self.grip.as_ref()?;
        let body = self.w.bodies.get(self.moving.get(&g.id)?.body)?;
        let p = body.position();
        Some(back(p.rotation * g.local + p.translation))
    }

    /// Lets go of the held object; with `throw` (a direction), it flies off along it
    /// ([`THROW_IMPULSE`] over its mass, at most [`THROW_MAX_SPEED`]), else it keeps the
    /// way it was moving. Returns the object let go.
    pub fn release(&mut self, throw: Option<Vec3>) -> Option<u32> {
        let g = self.grip.take()?;
        if let Some(m) = self.moving.get_mut(&g.id) {
            m.held = false;
            m.age = 0.0;
            m.still = 0.0;
            if let Some(body) = self.w.bodies.get_mut(m.body) {
                if let Some(d) = throw.map(|d| d.normalize_or_zero()).filter(|d| *d != Vec3::ZERO) {
                    let speed = (THROW_IMPULSE / g.mass.max(0.1)).min(THROW_MAX_SPEED);
                    body.set_linvel(v(d * speed), true);
                }
                body.wake_up(true);
            }
        }
        Some(g.id)
    }

    /// Object `id`'s world matrix now (game units, its scale), while it moves here.
    pub fn pose(&self, id: u32) -> Option<Mat4> {
        let m = self.moving.get(&id)?;
        let p = self.w.bodies.get(m.body)?.position();
        let q = Quat::from_xyzw(p.rotation.x, p.rotation.y, p.rotation.z, p.rotation.w).normalize();
        let c = back(p.translation);
        let t = c - q * (m.centre * m.scale);
        let out = Mat4::from_scale_rotation_translation(Vec3::splat(m.scale), q, t);
        out.is_finite().then_some(out)
    }

    /// How fast object `id` goes for what it knocks along: one that trembles in its place
    /// ([`CALM_TIME`]) knocks nothing.
    pub fn knock_speed(&self, id: u32) -> Option<f32> {
        let m = self.moving.get(&id)?;
        if m.calm >= CALM_KNOCK { Some(0.0) } else { self.speed(id) }
    }

    /// The middle of object `id` and how far it reaches down from there, while it moves here.
    pub fn middle(&self, id: u32) -> Option<(Vec3, f32)> {
        let m = self.moving.get(&id)?;
        let b = self.w.bodies.get(m.body)?;
        let c = back(b.position().translation);
        let low = b.colliders().iter().filter_map(|c| Some(self.w.colliders.get(*c)?.compute_aabb().mins.z)).fold(f32::MAX, f32::min) / K;
        (c.is_finite() && low.is_finite()).then_some((c, (c.z - low).max(0.0)))
    }

    /// Object `id` pressed through the land (a tumbleweed the wind holds against a rock) is
    /// set back on it, `up` higher, and falls no more.
    pub fn lift(&mut self, id: u32, up: f32) {
        let Some(m) = self.moving.get(&id).filter(|m| !m.held && up.is_finite()) else { return };
        let Some(b) = self.w.bodies.get_mut(m.body) else { return };
        let mut at = back(b.position().translation);
        at.z += up;
        let mut vel = back(b.linvel());
        vel.z = vel.z.max(0.0);
        b.set_translation(v(at), true);
        b.set_linvel(v(vel), true);
    }

    /// Things put in motion that lie sunk in their floor beyond their middle (a tin or a clipboard
    /// the makers let into it: harmless while asleep) are set on it: a floor's triangles push a
    /// thing out by the side its middle is on, and these fell through it for good. Sunk is one
    /// whose own reach upwards crosses the ground while nothing is under it within its own reach
    /// downwards; or which lies just below the ground and has none at all under it.
    fn seat(&mut self) {
        /// How far under its lowest point its own floor may lie, game units [design].
        const SLACK: f32 = 2.0;
        /// How far over a thing with nothing under it its floor may be, and how far down is
        /// looked (the ground is gathered 350 around), game units [design].
        const BURIED: f32 = 10.0;
        const DEEP: f32 = 340.0;
        let Some(ground) = self.ground.as_ref().and_then(|g| self.w.colliders.get(g.0)) else { return };
        let mut up = Vec::new();
        for (&id, m) in self.moving.iter_mut().filter(|(_, m)| !m.seated) {
            m.seated = true;
            let Some(b) = self.w.bodies.get(m.body).filter(|_| !m.held) else { continue };
            let c = b.position().translation;
            let (low, high) = b.colliders().iter().filter_map(|c| Some(self.w.colliders.get(*c)?.compute_aabb())).fold((c.z, c.z), |r, a| (r.0.min(a.mins.z), r.1.max(a.maxs.z)));
            let meets = |way: f32, far: f32| ground.shape().cast_ray(ground.position(), &Ray::new(c.into(), Vector::new(0.0, 0.0, way)), far, false);
            let Some(over) = meets(1.0, high - c.z + BURIED * K) else { continue };
            let deep = if over <= high - c.z { c.z - low + SLACK * K } else { DEEP * K };
            if meets(-1.0, deep).is_none() {
                up.push((id, (over + c.z - low) / K + GROUND_SHELL));
            }
        }
        for (id, by) in up {
            self.lift(id, by);
            // (The way it is judged at rest by starts here.)
            if let Some(m) = self.moving.get_mut(&id) {
                m.kept.0.z += by;
            }
        }
    }

    /// Takes object `id` out of the world (its pose is the caller's to keep).
    pub fn remove(&mut self, id: u32) {
        if self.grip.as_ref().is_some_and(|g| g.id == id) {
            self.grip = None;
        }
        if let Some(m) = self.moving.remove(&id) {
            self.w.remove_body_with_colliders(m.body, true);
            if self.moving.is_empty() {
                self.calmed.clear();
            } else if m.calm > 0 {
                self.calmed.insert(id, m.calm);
            }
        }
    }

    /// Drives the held object, steps the world by `dt` (fixed steps, at most
    /// [`MAX_STEPS`]), lets go of a held object caught far from its target. Returns the
    /// objects that came to rest (still here: the caller keeps their pose, then removes
    /// them) and whether the held one was let go this way.
    pub fn step(&mut self, dt: f32) -> (Vec<u32>, Option<u32>) {
        self.step_wind(dt, 0.0)
    }

    pub fn len(&self) -> usize { self.moving.len() }

    pub fn step_wind(&mut self, dt: f32, speed: f32) -> (Vec<u32>, Option<u32>) {
        if self.moving.is_empty() {
            self.acc = 0.0;
            return (Vec::new(), None);
        }
        self.seat();
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let limit = step_limit(dt);
        self.acc = (self.acc + dt).min(STEP * limit as f32);
        // The time simulated (a long frame counts as its steps only).
        let mut stepped = 0.0;
        let begun = std::time::Instant::now();
        for _ in 0..limit {
            if self.acc + 1e-7 < STEP { break; }
            if stepped > 0.0 && begun.elapsed().as_secs_f32() * 1000.0 >= STEP_BUDGET_MS {
                self.acc = 0.0;
                break;
            }
            let h = if self.dear && self.grip.is_none() && self.acc + 1e-7 >= 2.0 * STEP { 2.0 * STEP } else { STEP };
            self.w.integration_parameters.dt = h;
            self.acc = (self.acc - h).max(0.0);
            stepped += h;
            let one = std::time::Instant::now();
            self.drive();
            // bhkWindListener_SetWind (blk_00c60000_o2.cpp @fnv 0x00c74550)
            // and Update (blk_00c60000_od_o2_nood_variant.cpp @fnv 0x00c74570).
            // Rapier approximation: bounded gust per awake body, never wake sleepers.
            // Sky constructor starts at one radian. Use NVForever tumble.rs
            // three-second drive and 200 unit/s limit, not a continuous force.
            if speed > 0.0 {
                for (&id, m) in &self.moving {
                    if !m.wind || m.held || m.age >= 3.0 { continue; }
                    let Some(b) = self.w.bodies.get_mut(m.body) else { continue };
                    if b.is_sleeping() { continue; }
                    let phase = (id % 997) as f32 + 3.0 * (m.age + stepped);
                    let angle = 1.0 + std::f32::consts::FRAC_PI_4 * phase.sin();
                    let strength = (250.0 * speed * (0.75 + 0.5 * phase.cos())).min(250.0);
                    let mut vel = back(b.linvel());
                    let dir = Vec3::new(-angle.sin(), angle.cos(), 0.0);
                    let dv = (200.0 - vel.dot(dir)).clamp(0.0, strength * h / m.mass);
                    vel += dir * dv;
                    b.set_linvel(v(vel), false);
                }
            }
            let from = places(&self.w, self.moving.values().map(|m| m.body));
            self.w.step();
            hold_back(&mut self.w, &from, || self.ground.iter().map(|g| g.0).chain(self.statics.values().flat_map(|s| s.0.iter().copied())));
            #[cfg(not(test))]
            {
                let ms = one.elapsed().as_secs_f32() * 1000.0;
                self.dear = ms >= if self.dear { LIGHT_MS } else { DEAR_MS };
            }
            #[cfg(test)]
            let _ = one;
        }
        let dt = stepped;
        // Caught on something far from where it is wanted: dropped.
        let mut dropped = None;
        if let Some(at) = self.grip_point() {
            let g = self.grip.as_mut().expect("a grip point has a grip");
            g.far = if (at - g.target).length() > DROP_GAP { g.far + dt } else { 0.0 };
            if g.far >= DROP_AFTER {
                dropped = self.release(None);
            }
        }
        let mut rested = Vec::new();
        for (id, m) in self.moving.iter_mut() {
            m.age += dt;
            if m.held {
                continue;
            }
            let Some(b) = self.w.bodies.get_mut(m.body) else {
                rested.push(*id);
                continue;
            };
            m.marked += dt;
            if m.marked >= CALM_TIME && !m.wind {
                let at = back(b.position().translation);
                m.calm = if at.distance(m.mark) < CALM_WAY { (m.calm + 1).min(CALM_REST) } else { 0 };
                (m.mark, m.marked) = (at, 0.0);
                let more = CALM_DAMPING * m.calm as f32;
                b.set_linear_damping(LINEAR_DAMPING + more);
                b.set_angular_damping(ANGULAR_DAMPING + more);
            }
            let at = b.position();
            let now = (back(at.translation), Quat::from_xyzw(at.rotation.x, at.rotation.y, at.rotation.z, at.rotation.w).normalize());
            if b.is_sleeping() || (now.0.distance(m.kept.0) < REST_WAY && now.1.angle_between(m.kept.1) < REST_TURN) {
                m.still += dt;
            } else {
                (m.still, m.kept) = (0.0, now);
            }
            if m.still >= REST_TIME || m.age >= MAX_SECONDS || (m.calm >= CALM_REST && m.marked == 0.0) {
                rested.push(*id);
            }
        }
        (rested, dropped)
    }

    /// One step's drive of the held body (see the module notes).
    fn drive(&mut self) {
        let Some(g) = self.grip.as_ref() else { return };
        let Some(h) = self.moving.get(&g.id).map(|m| m.body) else {
            self.grip = None;
            return;
        };
        let up = -self.w.gravity * STEP;
        let (local, target, mass, p) = (g.local, g.target, g.mass, g.params);
        let Some(body) = self.w.bodies.get_mut(h) else {
            self.grip = None;
            return;
        };
        let pose = *body.position();
        let at = pose.rotation * local + pose.translation;
        let gap = v(target) - at;
        let want = (gap * p.stiffness).clamp_length_max(p.max_speed * K);
        let now = body.linvel();
        let max_dv = p.max_force / mass.max(1e-3) * STEP * K;
        let vel = now + (want - now).clamp_length_max(max_dv) + up;
        if vel.is_finite() {
            body.set_linvel(vel, true);
        }
        let spin = body.angvel() * p.spin_kept.clamp(0.0, 1.0).powf(STEP);
        body.set_angvel(spin, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_in_motion_stops_against_one_lying_in_its_way_and_pushes_one_in_motion() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        // A wall of a box at x 60, and a box shoved at it.
        w.set_statics(&[Form { id: 9, pose: Mat4::from_translation(Vec3::new(60.0, 0.0, 20.0)), centre: Vec3::ZERO, half: Vec3::new(10.0, 40.0, 20.0), mass: 1.0, radius: None, shape: None }]);
        assert!(w.wake(7, Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)), Vec3::ZERO, Vec3::splat(10.0), 5.0));
        for _ in 0..60 {
            w.shove(7, Vec3::new(300.0, 0.0, 0.0));
            w.step(1.0 / 30.0);
        }
        let x = w.pose(7).unwrap().w_axis.x;
        assert!(x < 52.0, "stopped by the box at 60 (its face is at 50): x {x}");
        // Two in motion meet: the shoved one does not go through the other.
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        assert!(w.wake(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)), Vec3::ZERO, Vec3::splat(10.0), 5.0));
        assert!(w.wake(2, Mat4::from_translation(Vec3::new(50.0, 0.0, 10.0)), Vec3::ZERO, Vec3::splat(10.0), 5.0));
        for _ in 0..40 {
            w.shove(1, Vec3::new(250.0, 0.0, 0.0));
            w.step(1.0 / 30.0);
        }
        let (a, b) = (w.pose(1).unwrap().w_axis.x, w.pose(2).unwrap().w_axis.x);
        assert!(a < b, "the first stays behind the second: {a} {b}");
        assert!(b > 60.0, "the second was pushed on: {b}");
    }

    #[test]
    fn nothing_flies_through_the_floor_or_a_wall() {
        // Small things at speeds of many times their size a step.
        for (vel, dear) in [Vec3::new(0.0, 0.0, -3000.0), Vec3::new(900.0, 0.0, -2500.0), Vec3::new(3000.0, 0.0, 0.0)].into_iter().flat_map(|v| [(v, false), (v, true)]) {
            let mut w = LooseWorld::new();
            w.dear = dear;
            w.set_ground(&floor(), Vec3::ZERO);
            w.set_statics(&[Form { id: 9, pose: Mat4::from_translation(Vec3::new(120.0, 0.0, 100.0)), centre: Vec3::ZERO, half: Vec3::new(1.0, 200.0, 100.0), mass: 1.0, radius: None, shape: None }]);
            assert!(w.wake(7, Mat4::from_translation(Vec3::new(0.0, 0.0, 40.0)), Vec3::ZERO, Vec3::splat(1.5), 1.0));
            let h = w.moving[&7].body;
            w.w.bodies.get_mut(h).unwrap().set_linvel(v(vel), true);
            for _ in 0..60 {
                w.step(1.0 / 30.0);
                let at = w.pose(7).unwrap().w_axis;
                assert!(at.z > -1.0 && at.x < 121.0, "{vel}: at {at}");
            }
        }
    }

    #[test]
    fn dear_steps_come_to_rest_where_the_others_do() {
        // Dropped and pushed: as long in the air, and at rest on the floor, not in it.
        let run = |dear: bool| {
            let mut w = LooseWorld::new();
            w.dear = dear;
            w.set_ground(&floor(), Vec3::ZERO);
            assert!(w.wake(7, Mat4::from_translation(Vec3::new(0.0, 0.0, 60.0)), Vec3::ZERO, Vec3::new(4.0, 4.0, 6.0), 1.0));
            w.shove(7, Vec3::X * 80.0);
            let (mut down, mut last, mut still) = (None, Vec3::ZERO, None);
            for n in 0..300 {
                let rested = w.step(1.0 / 30.0).0;
                let Some(at) = w.pose(7) else { break };
                last = at.w_axis.truncate();
                if last.z < 8.0 && down.is_none() { down = Some(n) }
                if rested.contains(&7) { still = Some(n); break }
            }
            (down.expect("lands"), last, still.expect("rests"))
        };
        let (a, b) = (run(false), run(true));
        assert!((a.0 as i32 - b.0 as i32).abs() <= 1, "{a:?} {b:?}");
        assert!(a.1.z > 5.9 && a.1.z < 7.0 && a.1.distance(b.1) < 2.0, "{a:?} {b:?}");
    }

    #[test]
    fn ground_gathered_twice_is_there_once() {
        let mut w = LooseWorld::new();
        let twice: Vec<[Vec3; 3]> = floor().into_iter().chain(floor()).collect();
        w.set_ground_around(&twice, vec![Vec3::ZERO, Vec3::X * 210.0]);
        let g = w.ground.as_ref().unwrap().0;
        let mesh = w.w.colliders.get(g).unwrap().shape().as_trimesh().unwrap();
        assert_eq!(mesh.indices().len(), floor().len());
    }

    #[test]
    fn one_through_the_land_is_set_back_on_it() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        assert!(w.wake_as(&Form { id: 7, pose: Mat4::from_translation(Vec3::new(0.0, 0.0, -40.0)), centre: Vec3::ZERO, half: Vec3::splat(20.0), mass: 5.0, radius: Some(20.0), shape: None }));
        w.step(1.0 / 30.0);
        let (at, down) = w.middle(7).unwrap();
        assert!(at.z < -39.0 && (down - 20.0).abs() < 1.0, "{at:?} {down}");
        w.lift(7, down - at.z);
        for _ in 0..30 {
            w.step(1.0 / 30.0);
        }
        let z = w.pose(7).unwrap().w_axis.z;
        assert!((z - 20.0).abs() < 2.0, "lies on the land: {z}");
    }

    #[test]
    fn one_let_into_its_floor_comes_out_on_top() {
        // Its middle a unit under the floor; wholly under it; and one under a table's top, with
        // the floor below, which stays under it.
        for (z, half, want) in [(-1.0, 3.0, 3.0), (-8.0, 3.0, 3.0)] {
            let mut w = LooseWorld::new();
            w.set_ground(&floor(), Vec3::ZERO);
            assert!(w.wake(7, Mat4::from_translation(Vec3::new(0.0, 0.0, z)), Vec3::ZERO, Vec3::splat(half), 5.0));
            for _ in 0..40 {
                w.step(1.0 / 30.0);
            }
            let at = w.pose(7).unwrap().w_axis.z;
            assert!((at - want).abs() < 1.5, "from {z}: lies at {at}");
        }
        let mut w = LooseWorld::new();
        let mut tris = floor().to_vec();
        tris.extend(floor().into_iter().map(|t| t.map(|p| p + Vec3::Z * 30.0)));
        w.set_ground(&tris, Vec3::ZERO);
        assert!(w.wake(7, Mat4::from_translation(Vec3::new(0.0, 0.0, 20.0)), Vec3::ZERO, Vec3::splat(3.0), 5.0));
        for _ in 0..40 {
            w.step(1.0 / 30.0);
        }
        let at = w.pose(7).unwrap().w_axis.z;
        assert!((at - 3.0).abs() < 1.5, "under the table: {at}");
    }

    #[test]
    fn a_shoved_box_slides_along_the_push() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        let pose = Mat4::from_translation(Vec3::new(0.0, 0.0, 30.0));
        assert!(w.wake(7, pose, Vec3::ZERO, Vec3::new(20.0, 20.0, 30.0), 50.0));
        for _ in 0..30 {
            w.shove(7, Vec3::new(150.0, 0.0, 0.0));
            w.step(1.0 / 30.0);
        }
        let at = w.pose(7).unwrap().w_axis;
        assert!(at.x > 60.0 && at.y.abs() < 20.0, "{at:?}");
        assert_eq!(w.quietest_free(), Some(7));
    }

    pub(super) fn floor() -> Vec<[Vec3; 3]> {
        let (a, b, c, d) = (Vec3::new(-500.0, -500.0, 0.0), Vec3::new(500.0, -500.0, 0.0), Vec3::new(500.0, 500.0, 0.0), Vec3::new(-500.0, 500.0, 0.0));
        vec![[a, b, c], [a, c, d]]
    }

    #[test]
    fn dropped_box_matches_uninterrupted_fall_after_missed_frames() {
        let fall = |n: usize| {
            let mut w = LooseWorld::new();
            assert!(w.wake(7, Mat4::from_translation(Vec3::Z * 150.0), Vec3::ZERO, Vec3::splat(5.0), 2.0));
            for _ in 0..24/n { w.step(STEP * n as f32); }
            w.pose(7).unwrap().w_axis.z
        };
        assert_eq!(fall(4), fall(2));
        assert_eq!(fall(3), fall(1));
    }

    #[test]
    fn a_dropped_box_falls_to_the_floor_and_rests() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        let pose = Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0));
        assert!(w.wake(7, pose, Vec3::ZERO, Vec3::splat(5.0), 2.0));
        let mut rested = false;
        for _ in 0..300 {
            if w.step(1.0 / 30.0).0.contains(&7) {
                rested = true;
                break;
            }
        }
        assert!(rested, "came to rest");
        let z = w.pose(7).unwrap().w_axis.z;
        assert!((z - 5.0).abs() < 2.0, "on the floor: {z}");
    }

    #[test]
    fn two_boxes_far_apart_each_fall_on_ground_of_their_own() {
        let mut w = LooseWorld::new();
        let far = Vec3::new(3000.0, 0.0, 0.0);
        let mut tris = floor();
        tris.extend(floor().into_iter().map(|t| t.map(|p| p + far)));
        w.set_ground_around(&tris, vec![Vec3::ZERO, far]);
        assert!(w.ground_near(far + Vec3::X * 100.0, 250.0) && !w.ground_near(far * 0.5, 250.0));
        assert!(w.wake(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0)), Vec3::ZERO, Vec3::splat(5.0), 2.0));
        assert!(w.wake(2, Mat4::from_translation(far + Vec3::Z * 100.0), Vec3::ZERO, Vec3::splat(5.0), 2.0));
        for _ in 0..90 {
            w.step(1.0 / 30.0);
        }
        for id in [1, 2] {
            let z = w.pose(id).unwrap().w_axis.z;
            assert!((z - 5.0).abs() < 2.0, "box {id} on its floor: {z}");
        }
    }

    #[test]
    fn a_held_box_follows_its_target_and_a_long_frame_does_not_fling_it() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        w.wake(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 5.0)), Vec3::ZERO, Vec3::splat(5.0), 3.0);
        assert_eq!(w.grab(1, Vec3::new(0.0, 0.0, 5.0), HoldParams::default()), Some(3.0));
        w.set_target(Vec3::new(0.0, 60.0, 80.0));
        for _ in 0..60 {
            w.step(1.0 / 30.0);
        }
        let p = w.grip_point().unwrap();
        assert!((p - Vec3::new(0.0, 60.0, 80.0)).length() < 5.0, "held near the target: {p}");
        // A 1 s hitch is three steps.
        let before = w.grip_point().unwrap();
        w.set_target(Vec3::new(0.0, 60.0, 400.0));
        w.step(1.0);
        let moved = (w.grip_point().unwrap() - before).length();
        assert!(moved < 700.0 * 3.0 / 60.0 + 1.0, "moved {moved}");
        // Thrown: it flies off along the view.
        assert_eq!(w.release(Some(Vec3::Y)), Some(1));
        w.step(1.0 / 60.0);
        assert!(w.holding().is_none());
    }
}


#[cfg(test)]
mod wind_tests {
    use super::*;
    #[test]
    fn only_flagged_bodies_roll_in_wind() {
        for (radius, speed, rolls) in [(None, 1.0, false), (Some(48.0), 0.0, false), (Some(48.0), 0.5, true)] {
            let mut w = LooseWorld::new();
            w.set_ground(&super::tests::floor(), Vec3::ZERO);
            assert!(w.wake_as(&Form { id: 7, pose: Mat4::from_translation(Vec3::Z * 48.0), centre: Vec3::ZERO, half: Vec3::splat(48.0), mass: 2.5, radius: radius, shape: None }));
            for _ in 0..60 { w.step_wind(1.0/30.0, speed); }
            let pose = w.pose(7).unwrap();
            assert_eq!(pose.w_axis.x < -5.0, rolls, "{pose:?}");
            if rolls { assert!(pose.z_axis.z < 0.999); }
        }
    }
}
