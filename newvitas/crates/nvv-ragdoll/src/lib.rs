//! Ragdolls of the dead: the Havok bodies and constraints of a skeleton (cooked by
//! `nvv-actors` from NVForever's `fnv_collide::ragdoll`, `actors/ragdolls/*.txt`), turned
//! into rapier bodies and joints the way NVForever's `fnv_phys::ragdoll` does
//! (docs/spec-notes/ragdoll.md there): a ball joint with the twist limited and the cone and
//! the plane cones each a joint of their own, hinges with their range, damping motors on
//! the free turns. Simulated in metres (70 game units a metre, as fnv-phys) at 60 steps a
//! second against the ground near the body (the caller's triangles).
//!
//! Made for a handheld: [`MAX_ACTIVE`] ragdolls move at once, or up to [`MOST_ACTIVE`] still falling (the calmest free one is
//! frozen where it lies), and a ragdoll at rest (or after [`MAX_SECONDS`]) is frozen: its
//! bodies leave the world and its last pose is kept.
//!
//! How a corpse falls and stops [as NVForever's engine/nvforever/src/ragdoll.rs, design
//! there]: the shot's shove goes to the body nearest the part it struck, the rest of the
//! body only a share of it, so the corpse crumples about the hit instead of sliding off
//! whole; it is at rest when its bones' net motion over [`CALM_WINDOW`] stays under
//! [`CALM_SPEED`] and [`CALM_SPIN`] for [`CALM_TIME`] (velocities flip while a limb
//! presses on a joint limit and goes nowhere), and before it is frozen its motion is
//! damped out over [`SETTLE`] seconds, so that a rolling head does not stop dead.

pub mod lent;
pub mod loose;
// NVForever's hulls that keep their whole face in contact, from its own files (rapier only;
// the crate itself would bring the plugin readers and a slower rapier build with it).
#[allow(dead_code)]
#[path = "../../../../nvforever/crates/fnv-phys/src/hull.rs"]
mod hull;
#[allow(dead_code)]
#[path = "../../../../nvforever/crates/fnv-phys/src/tapered_cylinder.rs"]
mod tapered_cylinder;

use glam::{Mat3, Mat4, Quat, Vec3};
use rapier3d::math::{Matrix, Pose, Rotation, Vector};
use rapier3d::prelude::*;
use std::collections::HashMap;

/// Metres per game unit.
pub const K: f32 = 1.0 / 70.0;
/// Ragdolls moving at once.
pub const MAX_ACTIVE: usize = 3;
/// So many while the others are still falling: one stopped in the air to make room hung there
/// (three killed by one blast, or in a big fight) [design].
pub const MOST_ACTIVE: usize = 6;
/// A ragdoll is frozen this long after it fell at the latest.
pub const MAX_SECONDS: f32 = 4.5;
/// Rest: the bones' net motion over a window, game units and radians a second, held for
/// this long (NVForever's CALM_SPEED, CALM_SPIN, CALM_TIME, CALM_WINDOW).
pub const CALM_SPEED: f32 = 12.0;
pub const CALM_SPIN: f32 = 0.6;
pub const CALM_TIME: f32 = 0.75;
pub const CALM_WINDOW: f32 = 0.25;
/// The motion damped out over this long before a ragdoll is frozen, seconds [design].
pub const SETTLE: f32 = 0.45;
/// A body is down when its weight as a whole moves slower than this over a window, game
/// units a second (a fall from standing passes it in its first window), and off again past
/// twice it (sliding or rolling down a slope) [design].
pub const LANDED_SPEED: f32 = 40.0;
/// Once it is down its limbs are damped more and more over this long, then it settles: a
/// creature's small bodies on many joints never come to rest by themselves (geckos twitched
/// for seconds after death: the user, 2026-12-24) [design].
pub const LANDED_TIME: f32 = 1.0;
/// The damping added by then, per second [design].
const LANDED_DAMPING: f32 = 10.0;
/// Down is low as well as slow: its weight at no more than this share of the height over its
/// lowest part it died at, or [`LOW`] game units. A body going over from standing starts as slow
/// as one that lies, and was damped as one: it fell in slow motion (the user, 2026-12-26).
const LOW_SHARE: f32 = 0.6;
const LOW: f32 = 25.0;
/// Down whatever its height after this long (leaning on a wall, sitting on a rail), seconds.
const LEANING: f32 = 2.5;
/// What still drops faster than this, metres a second, is not damped: it falls at its own speed.
const DROPPING: f32 = 0.5;
/// The fastest a body goes and turns, units and radians a second [NVForever's ragdoll.rs
/// `LIFTED_SPEED` and `LIFTED_SPIN`, design there].
pub const FASTEST: f32 = 1200.0;
pub const FASTEST_SPIN: f32 = 20.0;
/// The share of the shot's shove the bodies it did not strike get [design].
pub const SHOVE_REST: f32 = 0.25;
const STEP: f32 = 1.0 / 60.0;

// havok/physics/dynamics/world/hkpworld.cpp @fnv 0x00c6ae70 steps by
// physics delta. Vita scheduling: recover up to three 30 Hz frames per worker
// dispatch, with one tick of scheduling jitter. Bound long hitches.

/// A dispatch's time over this is no lag but a stall of the whole game (a place being loaded):
/// [`MAX_STEPS`] ticks of it, no more, so that nothing falls while nobody could see it [design].
const HITCH: f32 = 0.5;
const MAX_STEPS: usize = 3;
/// The longest substep a lagging worker takes (two 60 Hz ticks) [design].
const MAX_H: f32 = 2.0 * STEP;

/// The steps a dispatch takes for `acc` seconds owed, `dt` of them new: how many and how
/// long each. bhkWorld::StepSimulation (@fnv 0x00c6ae70, decomp
/// havok/physics/dynamics/world/hkpworld.cpp) steps until the simulation reaches the
/// frame's time marker, so the world keeps the game's time. A Vita worker that lags (a
/// gecko's 25 bodies cost 5 to 15 ms a step on the device) got dispatches of 0.12 to 0.15 s
/// and stepped 3 ticks of them: the falls ran at a third of their speed and settled late
/// (reports/local/cx-room-1221/room-end.log). Up to 6 ticks are taken as before; a lag
/// beyond them is caught up in 6 longer substeps (at most [`MAX_H`]), the same cost. Up
/// to [`HITCH`] only what is beyond those is lost. (It was cut to 3 ticks: in a big fight, with the
/// worker over 0.25 s behind, bodies fell at a fifth of their speed.)
///
/// `cost`: what a step took of late, ms. One that takes over half a tick could not keep up in
/// ticks: it fell behind until six were owed, and the body moved seven times a second. Steps of
/// two ticks keep it with the frames.
fn plan_steps(acc: f32, cost: f32) -> (usize, f32) {
    let owed = ((acc + 1e-7) / STEP).floor() as usize;
    if cost > STEP * 500.0 && owed <= 12 {
        return (owed / 2, MAX_H);
    }
    if owed <= 6 {
        (owed, STEP)
    } else {
        (6, (acc / 6.0).min(MAX_H))
    }
}
/// fnv-phys's `JOINT_DAMPING` and `MAX_FRICTION`, and its limit clamp.
const JOINT_DAMPING: f32 = 6.0;
const MAX_FRICTION: f32 = 1.0;
const MAX_LIMIT: f32 = 3.0;

/// A rigid pose as the cooked files hold it: game units, a row-major 3 × 3 rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Iso {
    pub t: [f32; 3],
    pub r: [f32; 9],
}

impl Iso {
    pub fn mat4(&self) -> Mat4 {
        let m = Mat3::from_cols_array(&self.r).transpose();
        Mat4::from_cols(m.x_axis.extend(0.0), m.y_axis.extend(0.0), m.z_axis.extend(0.0), Vec3::from(self.t).extend(1.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeDef {
    Box([f32; 3]),
    Sphere(f32),
    Capsule([f32; 3], [f32; 3], f32),
    Hull(Vec<[f32; 3]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct BodyDef {
    pub bone: usize,
    pub mass: f32,
    pub friction: f32,
    pub restitution: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// The body's frame relative to its bone.
    pub frame: Iso,
    /// The shapes in the body's frame.
    pub shapes: Vec<(Iso, ShapeDef)>,
    /// What it takes to turn it: kg times game units squared, rows of a 3 x 3 in the body's
    /// frame. None in older cooks: worked out from the shapes.
    pub inertia: Option<[f32; 9]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JointKind {
    Ragdoll { twist_a: [f32; 3], plane_a: [f32; 3], twist_b: [f32; 3], plane_b: [f32; 3], cone_max: f32, plane_min: f32, plane_max: f32, twist_min: f32, twist_max: f32 },
    Hinge { axis_a: [f32; 3], perp_a: [f32; 3], axis_b: [f32; 3], perp_b: [f32; 3], limits: Option<[f32; 2]> },
    Spring(f32),
    Ball,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JointDef {
    /// The attached body and the one it hangs from (indices into the bodies).
    pub a: usize,
    pub b: usize,
    pub pivot_a: [f32; 3],
    pub pivot_b: [f32; 3],
    pub kind: JointKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RagdollDef {
    pub bodies: Vec<BodyDef>,
    pub joints: Vec<JointDef>,
    /// Which bodies meet one another, a bit each ([`RagdollDef::learn`]).
    meets: std::sync::OnceLock<Vec<u64>>,
}

impl RagdollDef {
    /// Works out, once, which of the bodies meet one another from the skeleton's bones as it
    /// stands (`bind`, by bone, game units): those not joined whose shapes are more than
    /// [`SELF_COLLISION_GAP`] apart there [NVForever fnv-phys ragdoll.rs `build_ragdoll`].
    pub fn learn(&self, bind: &[Mat4]) {
        self.meets.get_or_init(|| {
            let n = self.bodies.len().min(64);
            let at: Vec<Option<Vec<(Pose, SharedShape)>>> = self.bodies.iter().take(n).map(|b| bind.get(b.bone).and_then(|m| placed_shapes(b, m))).collect();
            let mut out = vec![0u64; n];
            for i in 0..n {
                for j in i + 1..n {
                    if self.joints.iter().any(|k| (k.a, k.b) == (i, j) || (k.a, k.b) == (j, i)) {
                        continue;
                    }
                    if let (Some(a), Some(b)) = (&at[i], &at[j]) {
                        if apart(a, b, SELF_COLLISION_GAP * K) {
                            out[i] |= 1 << j;
                            out[j] |= 1 << i;
                        }
                    }
                }
            }
            out
        });
    }

    /// How deep, in game units, the worst of the bodies that may meet lie in one another with
    /// the bones at `bones` (0 before [`Self::learn`]).
    pub fn pressed(&self, bones: &[Mat4]) -> f32 {
        let meets = self.meets.get().map_or(&[][..], |m| m);
        let at: Vec<_> = self.bodies.iter().map(|b| bones.get(b.bone).and_then(|m| placed_shapes(b, m)).unwrap_or_default()).collect();
        let mut worst = 0.0f32;
        for i in 0..meets.len() {
            for j in (i + 1..meets.len()).filter(|&j| meets[i] & 1 << j != 0) {
                for (pa, sa) in &at[i] {
                    for (pb, sb) in &at[j] {
                        if let Ok(Some(c)) = rapier3d::parry::query::contact(pa, sa.as_ref(), pb, sb.as_ref(), 0.0) {
                            worst = worst.max(-c.dist / K);
                        }
                    }
                }
            }
        }
        worst
    }

    /// Reads a cooked ragdoll file (`nvv-actors`' `ragdoll.rs` writes it).
    pub fn parse(text: &str) -> RagdollDef {
        let mut d = RagdollDef::default();
        for l in text.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            let f = |i: usize| w.get(i).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
            let v3 = |i: usize| [f(i), f(i + 1), f(i + 2)];
            let iso = |i: usize| Iso { t: v3(i), r: [f(i + 3), f(i + 4), f(i + 5), f(i + 6), f(i + 7), f(i + 8), f(i + 9), f(i + 10), f(i + 11)] };
            match w.first().copied() {
                Some("body") if w.len() >= 19 => d.bodies.push(BodyDef {
                    bone: w[1].parse().unwrap_or(0),
                    mass: f(2),
                    friction: f(3),
                    restitution: f(4),
                    linear_damping: f(5),
                    angular_damping: f(6),
                    frame: iso(7),
                    shapes: Vec::new(),
                    inertia: None,
                }),
                Some("inertia") if w.len() >= 10 => {
                    if let Some(b) = d.bodies.last_mut() {
                        b.inertia = Some(std::array::from_fn(|k| f(1 + k)));
                    }
                }
                Some("shape") if w.len() >= 14 => {
                    let at = iso(2);
                    let s = match w[1] {
                        "box" => ShapeDef::Box(v3(14)),
                        "sphere" => ShapeDef::Sphere(f(14)),
                        "capsule" => ShapeDef::Capsule(v3(14), v3(17), f(20)),
                        "hull" => {
                            let n: usize = w.get(14).and_then(|s| s.parse().ok()).unwrap_or(0);
                            ShapeDef::Hull((0..n).map(|k| v3(15 + 3 * k)).collect())
                        }
                        _ => continue,
                    };
                    if let Some(b) = d.bodies.last_mut() {
                        b.shapes.push((at, s));
                    }
                }
                Some("joint") if w.len() >= 10 => {
                    let kind = match w[9] {
                        "ragdoll" => JointKind::Ragdoll {
                            twist_a: v3(10),
                            plane_a: v3(13),
                            twist_b: v3(16),
                            plane_b: v3(19),
                            cone_max: f(22),
                            plane_min: f(23),
                            plane_max: f(24),
                            twist_min: f(25),
                            twist_max: f(26),
                        },
                        "hinge" => JointKind::Hinge {
                            axis_a: v3(10),
                            perp_a: v3(13),
                            axis_b: v3(16),
                            perp_b: v3(19),
                            limits: (w.get(22) != Some(&"-")).then(|| [f(22), f(23)]),
                        },
                        "spring" => JointKind::Spring(f(10)),
                        _ => JointKind::Ball,
                    };
                    d.joints.push(JointDef { a: w[1].parse().unwrap_or(0), b: w[2].parse().unwrap_or(0), pivot_a: v3(3), pivot_b: v3(6), kind });
                }
                _ => {}
            }
        }
        d.joints.retain(|j| j.a < d.bodies.len() && j.b < d.bodies.len() && j.a != j.b);
        d
    }
}

fn vec(v: [f32; 3]) -> Vector {
    Vector::new(v[0], v[1], v[2])
}

fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (l > 1e-6 && l.is_finite()).then(|| [v[0] / l, v[1] / l, v[2] / l])
}

/// The rotation whose x axis is `x` and whose y axis is `y` made square to it (fnv-phys).
fn frame(x: [f32; 3], y: [f32; 3]) -> Option<Rotation> {
    let x = unit(x)?;
    let d = x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let y = unit([y[0] - d * x[0], y[1] - d * x[1], y[2] - d * x[2]])?;
    let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    Some(Rotation::from_mat3(&Matrix::from_cols(vec(x), vec(y), vec(z))).normalize())
}

fn limit(j: &mut GenericJoint, axis: JointAxis, mask: JointAxesMask, lo: f32, hi: f32) {
    let (lo, hi) = (lo.clamp(-MAX_LIMIT, MAX_LIMIT), hi.clamp(-MAX_LIMIT, MAX_LIMIT));
    if !(lo.is_finite() && hi.is_finite()) {
        return;
    }
    if hi - lo < 1e-3 {
        j.lock_axes(mask);
    } else {
        j.set_limits(axis, [lo, hi]);
    }
}

/// fnv-phys's `joint`: body 1 is the joint's `b`, body 2 its `a`; pivots in metres.
fn joint(j: &JointDef, scales: [f32; 2]) -> GenericJoint {
    let [a, b] = scales;
    let (pa, pb) = (vec(j.pivot_a) * a, vec(j.pivot_b) * b);
    let ball = || GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES).local_anchor1(pb).local_anchor2(pa).build();
    let mut out = match j.kind {
        JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, twist_min, twist_max, .. } => match (frame(twist_a, plane_a), frame(twist_b, plane_b)) {
            (Some(fa), Some(fb)) => {
                let mut g = GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES).local_frame1(Pose::from_parts(pb, fb)).local_frame2(Pose::from_parts(pa, fa)).build();
                limit(&mut g, JointAxis::AngX, JointAxesMask::ANG_X, twist_min, twist_max);
                g
            }
            _ => ball(),
        },
        JointKind::Hinge { axis_a, perp_a, axis_b, perp_b, limits } => match (frame(axis_a, perp_a), frame(axis_b, perp_b)) {
            (Some(fa), Some(fb)) => {
                let mut g = GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES).local_frame1(Pose::from_parts(pb, fb)).local_frame2(Pose::from_parts(pa, fa)).build();
                if let Some([lo, hi]) = limits {
                    limit(&mut g, JointAxis::AngX, JointAxesMask::ANG_X, lo, hi);
                }
                g
            }
            _ => ball(),
        },
        JointKind::Spring(length) => RopeJointBuilder::new((length * (a + b) * 0.5).max(1e-4)).local_anchor1(pb).local_anchor2(pa).build().into(),
        JointKind::Ball => ball(),
    };
    out.set_contacts_enabled(false);
    for (axis, mask) in [(JointAxis::AngX, JointAxesMask::ANG_X), (JointAxis::AngY, JointAxesMask::ANG_Y), (JointAxis::AngZ, JointAxesMask::ANG_Z)] {
        if !out.locked_axes.contains(mask) && !matches!(j.kind, JointKind::Spring(_)) {
            out.set_motor_velocity(axis, 0.0, JOINT_DAMPING);
        }
    }
    out
}

/// fnv-phys's `cone_joints`: the cone and the plane cones of a ragdoll joint.
fn cone_joints(j: &JointDef, scales: [f32; 2]) -> Vec<GenericJoint> {
    let JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, cone_max, plane_min, plane_max, .. } = j.kind else { return Vec::new() };
    let (pa, pb) = (vec(j.pivot_a) * scales[0], vec(j.pivot_b) * scales[1]);
    let coupled = JointAxesMask::ANG_Y | JointAxesMask::ANG_Z;
    let cone_joint = |fa: Rotation, fb: Rotation, lo: f32, hi: f32| {
        let mut g = GenericJointBuilder::new(JointAxesMask::empty()).local_frame1(Pose::from_parts(pb, fb)).local_frame2(Pose::from_parts(pa, fa)).coupled_axes(coupled).build();
        g.set_limits(JointAxis::AngY, [lo, hi]);
        g.set_contacts_enabled(false);
        g
    };
    let mut out = Vec::new();
    let (pi, half_pi) = (std::f32::consts::PI, std::f32::consts::FRAC_PI_2);
    if let (Some(fa), Some(fb)) = (frame(twist_a, plane_a), frame(twist_b, plane_b)) {
        let cone = cone_max.abs();
        if cone.is_finite() && cone < pi {
            out.push(cone_joint(fa, fb, -1.0, cone));
        }
    }
    if let (Some(fa), Some(fb)) = (frame(twist_a, plane_a), frame(plane_b, twist_b)) {
        let lo = if plane_max.is_finite() && plane_max < half_pi { half_pi - plane_max } else { -1.0 };
        let hi = if plane_min.is_finite() && plane_min > -half_pi { half_pi - plane_min } else { 4.0 };
        if lo > 0.0 || hi < pi {
            out.push(cone_joint(fa, fb, lo, hi));
        }
    }
    out
}

/// A glam matrix (game units) as a rapier pose in metres (scale dropped).
fn pose_of(m: &Mat4) -> Option<Pose> {
    let (_, q, t) = m.to_scale_rotation_translation();
    let q = q.normalize();
    (q.is_finite() && t.is_finite()).then(|| Pose::from_parts(Vector::new(t.x * K, t.y * K, t.z * K), Rotation::from_xyzw(q.x, q.y, q.z, q.w)))
}

fn mat_of(p: &Pose) -> Mat4 {
    let q = p.rotation;
    let t = p.translation;
    Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x / K, t.y / K, t.z / K))
}

/// Bodies of one ragdoll closer than this as it stands never meet each other, game units
/// [NVForever fnv-phys ragdoll.rs `SELF_COLLISION_GAP`, design there].
pub const SELF_COLLISION_GAP: f32 = 1.0;

/// A body's shape in its own frame, in metres (`metres` a unit).
fn body_shapes(b: &BodyDef, metres: f32) -> Vec<(Pose, SharedShape)> {
    let mut out = Vec::with_capacity(b.shapes.len());
    for (at, s) in &b.shapes {
        let shape = match s {
            ShapeDef::Box(h) => SharedShape::cuboid((h[0] * metres).max(1e-3), (h[1] * metres).max(1e-3), (h[2] * metres).max(1e-3)),
            ShapeDef::Sphere(r) => SharedShape::ball((r * metres).max(1e-3)),
            ShapeDef::Capsule(a, c, r) => SharedShape::capsule(vec(*a) * metres, vec(*c) * metres, (r * metres).max(1e-3)),
            ShapeDef::Hull(p) => match SharedShape::convex_hull(&p.iter().map(|q| vec(*q) * metres).collect::<Vec<_>>()) {
                Some(s) => s,
                None => continue,
            },
        };
        let Some(mut local) = pose_of(&at.mat4()) else { continue };
        local.translation *= metres / K;
        out.push((local, shape));
    }
    out
}

/// A body's shapes in the world, its bone at `bone` (game units). None for a pose without one.
fn placed_shapes(b: &BodyDef, bone: &Mat4) -> Option<Vec<(Pose, SharedShape)>> {
    let m = *bone * b.frame.mat4();
    let scale = m.x_axis.truncate().length();
    let pose = pose_of(&m).filter(|_| scale.is_finite() && scale > 1e-6)?;
    Some(body_shapes(b, scale * K).into_iter().map(|(at, s)| (pose * at, s)).collect())
}

/// Whether all of `a` is more than `gap` metres from all of `b`.
fn apart(a: &[(Pose, SharedShape)], b: &[(Pose, SharedShape)], gap: f32) -> bool {
    a.iter().all(|(pa, sa)| b.iter().all(|(pb, sb)| rapier3d::parry::query::distance(pa, sa.as_ref(), pb, sb.as_ref()).is_ok_and(|d| d.distance > gap)))
}

/// A joint gives a little: held as hard as rapier can, one that starts past its limits threw
/// its limb round in a single step.
fn soft(mut j: GenericJoint) -> GenericJoint {
    j.softness = SpringCoefficients::new(120.0, 2.0);
    j
}

/// A body's mark: its ragdoll's slot and its place among the bodies.
fn mark(slot: usize, k: usize) -> u128 {
    1 << 64 | (slot as u128) << 16 | k as u128
}

/// Lets the bodies of one ragdoll meet that may ([`Active::meets`]).
struct Meets<'a>([Option<&'a [u64]>; MOST_ACTIVE]);

impl PhysicsHooks for Meets<'_> {
    fn filter_contact_pair(&self, c: &PairFilterContext) -> Option<SolverFlags> {
        let of = |h: Option<RigidBodyHandle>| h.and_then(|h| c.bodies.get(h)).map(|b| b.user_data).filter(|m| m >> 64 != 0).map(|m| ((m >> 16 & 0xFFFF) as usize, (m & 0xFFFF) as usize));
        let yes = match (of(c.rigid_body1), of(c.rigid_body2)) {
            (Some((s, a)), Some((t, b))) => s == t && b < 64 && self.0.get(s).copied().flatten().and_then(|m| m.get(a)).is_some_and(|m| m & 1 << b != 0),
            _ => true,
        };
        yes.then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }
}

struct Active {
    slot: usize,
    /// Which bodies meet one another now, a bit each, by the definition's order; and the pairs
    /// that will once they are apart: the pose it died in may have an arm in the chest, and
    /// limbs pushed out of there flew off as if cut (2026-11-28) [design].
    meets: Vec<u64>,
    waits: Vec<(usize, usize)>,
    /// The bodies by the definition's order.
    order: Vec<Option<RigidBodyHandle>>,
    /// (bone, body, the original scaled bone in the rigid body's local frame).
    bodies: Vec<(usize, RigidBodyHandle, Mat4)>,
    age: f32,
    /// The bodies' poses at the last window's start, the window's time, how long the
    /// motion has been calm, and when the settling began (its age then).
    marks: Vec<(Vec3, Quat)>,
    window: f32,
    calm: f32,
    settling: Option<f32>,
    /// Its age when it was down ([`LANDED_SPEED`]).
    landed: Option<f32>,
    /// How high its weight was over its lowest part when it began to fall, game units.
    stood: f32,
    /// The bodies' own damping, to settle from.
    damping: Vec<(f32, f32)>,
}

/// A ragdoll's bones in the world: (bone, matrix in game units).
pub type BonePoses = Vec<(usize, Mat4)>;

/// A ragdoll to start, made on the main thread and handed to the thread that steps the
/// world ([`RagdollWorld::spawn`]'s arguments).
pub struct SpawnRequest {
    pub id: u32,
    pub def: std::sync::Arc<RagdollDef>,
    pub bones: Vec<Mat4>,
    pub velocity: Vec3,
    pub ground: Vec<[Vec3; 3]>,
    /// The bone the killing hit struck (its part's), and the shove there (game units a
    /// second); the other bodies get [`SHOVE_REST`] of it.
    pub hit_bone: Option<usize>,
    pub shove: Vec3,
}

/// The player walking into a corpse, or dragging it: what to do to ragdoll `id`. Where it
/// lies frozen (or was never a ragdoll: a body placed dead) it is started again from
/// `bones` (the bones' world matrices as it lies) against `ground`.
pub struct PushRequest {
    pub id: u32,
    pub def: std::sync::Arc<RagdollDef>,
    pub bones: Vec<Mat4>,
    pub ground: Vec<[Vec3; 3]>,
    /// The point touched (game units) and the speed it is brought up to along `vel`, for the
    /// bodies within `radius` of it.
    pub at: Vec3,
    pub vel: Vec3,
    pub radius: f32,
}

/// A hold on the body of ragdoll `id` nearest `at` (game units).
pub struct GrabRequest {
    pub id: u32,
    pub def: std::sync::Arc<RagdollDef>,
    pub bones: Vec<Mat4>,
    pub ground: Vec<[Vec3; 3]>,
    pub at: Vec3,
}

/// One thing asked of the ragdolls' worker, in the order asked.
pub enum Request {
    Spawn(SpawnRequest),
    /// Retire an actor slot after all earlier requests for it.
    Retire(u32),
    /// Main thread retired the slot, worker cleanup still pending.
    Remove(u32),
    Push(PushRequest),
    Contact { id: u32, at: Vec3, vel: Vec3, radius: f32 },
    Grab(GrabRequest),
    /// Where the held body's grip point is wanted now.
    Target(Vec3),
    /// Let go of the held body; with a direction it is thrown along it.
    Release(Option<Vec3>),
}

impl RagdollWorld {
    /// Starts the ragdolls asked for, then steps by `dt` (one call a frame on a worker).
    pub fn run(&mut self, requests: Vec<SpawnRequest>, dt: f32) {
        self.run_all(requests.into_iter().map(Request::Spawn).collect(), dt);
    }

    /// [`RagdollWorld::run`] for every kind of request.
    pub fn run_all(&mut self, requests: Vec<Request>, dt: f32) {
        for r in requests {
            match r {
                Request::Retire(id) | Request::Remove(id) => self.remove(id),
                Request::Spawn(r) => {
                    self.spawn_hit(r.id, &r.def, &r.bones, r.velocity, &r.ground, r.hit_bone, r.shove);
                }
                Request::Contact { id, at, vel, radius } => {
                    self.contact(id, at, vel, radius);
                }
                Request::Push(p) => {
                    self.push(&p);
                }
                Request::Grab(g) => {
                    self.grab(&g, loose::HoldParams::default());
                }
                Request::Target(t) => self.set_grip_target(t),
                Request::Release(d) => self.release(d),
            }
        }
        self.update(dt);
    }
}

/// fnv-phys's `set_inertia` (nvforever/crates/fnv-phys/src/ragdoll.rs): a body turns with
/// `inertia` (kg m², rows, its own frame) about its mass centre; its mass and centre stay and
/// its shapes carry none. Changes nothing when the tensor's moments are not all positive.
fn set_inertia(w: &mut PhysicsWorld, body: RigidBodyHandle, inertia: [f32; 9]) -> bool {
    if let Some(b) = w.bodies.get_mut(body) {
        b.recompute_mass_properties_from_colliders(&w.colliders);
    }
    let Some(b) = w.bodies.get(body) else { return false };
    let mp = b.mass_properties().local_mprops;
    let props = MassProperties::with_inertia_matrix(mp.local_com, mp.mass(), Matrix::from_cols_array(&inertia).transpose());
    let moments = props.principal_inertia();
    if !(mp.mass() > 0.0 && moments.is_finite() && moments.min_element() > 0.0) {
        return false;
    }
    for c in b.colliders().to_vec() {
        w.colliders[c].set_density(0.0);
    }
    let b = &mut w.bodies[body];
    b.set_additional_mass_properties(props, true);
    b.recompute_mass_properties_from_colliders(&w.colliders);
    true
}

/// Where the middles of those of `bodies` awake are.
fn places(w: &PhysicsWorld, bodies: impl Iterator<Item = RigidBodyHandle>) -> Vec<(RigidBodyHandle, Vector)> {
    bodies.filter_map(|h| w.bodies.get(h).filter(|b| !b.is_sleeping()).map(|b| (h, b.position().translation))).collect()
}

/// No middle goes through what is `solid` in a step: it is set back from where it was led `from`
/// to where its way met it, on the side it came from, and goes on along it; what of it is in the
/// solid then the solver takes out. In place of rapier's continuous collision, which this version
/// runs for every moving body unless `max_ccd_substeps` is 0 and which sweeps the whole shape past
/// every triangle near: three quarters of a step's time, and nine tenths of the worst one's (12 ms
/// a frame for one thing kicked, 38 for five, on the Vita, 2026-12-24) [design].
fn hold_back<I: Iterator<Item = ColliderHandle>>(w: &mut PhysicsWorld, from: &[(RigidBodyHandle, Vector)], solid: impl Fn() -> I) {
    /// Off what it met, game units.
    const OFF: f32 = 0.5;
    for &(h, a) in from {
        let Some(to) = w.bodies.get(h).map(|b| b.position().translation) else { continue };
        let way = to - a;
        let len = way.length();
        if !(len > 0.1 * K) {
            continue;
        }
        let ray = Ray::new(a.into(), way / len);
        let met = solid()
            .filter_map(|c| w.colliders.get(c))
            .filter_map(|c| c.shape().cast_ray_and_get_normal(c.position(), &ray, len, false))
            .filter(|m| m.normal.dot(way) < 0.0)
            .min_by(|m, n| m.time_of_impact.total_cmp(&n.time_of_impact));
        let Some(m) = met else { continue };
        let Some(b) = w.bodies.get_mut(h) else { continue };
        b.set_translation(a + way / len * (m.time_of_impact - OFF * K).max(0.0), true);
        let vel = b.linvel();
        b.set_linvel(vel - m.normal * vel.dot(m.normal).min(0.0), true);
    }
}

/// A hold on one body of a ragdoll.
struct Grip {
    id: u32,
    body: RigidBodyHandle,
    /// The grip point in the body's frame, metres.
    local: Vector,
    mass: f32,
    target: Vec3,
    params: loose::HoldParams,
}

pub struct RagdollWorld {
    w: PhysicsWorld,
    grip: Option<Grip>,
    active: HashMap<u32, Active>,
    /// Frozen ragdolls' last poses.
    frozen: HashMap<u32, BonePoses>,
    ground: HashMap<u32, ColliderHandle>,
    acc: f32,
    /// What a step took of late, ms ([`plan_steps`]).
    cost: f32,
    /// The longest step of the last [`RagdollWorld::update`], ms (for the log).
    pub step_ms: f32,
}

impl Default for RagdollWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl RagdollWorld {
    pub fn new() -> RagdollWorld {
        let mut w = PhysicsWorld::new();
        w.integration_parameters.dt = STEP;
        // Swept collision ran for every body; a ray for its middle instead ([`hold_back`]).
        w.integration_parameters.max_ccd_substeps = 0;
        // Twice rapier's passes: 1.6 of a hundred joints lay over 15 degrees past their limits
        // where 2.5 did (39 skeletons, 24 falls each, example `limits`, 2026-12-26).
        w.integration_parameters.num_solver_iterations = 8;
        w.gravity = Vector::new(0.0, 0.0, -9.81);
        RagdollWorld {
            w,
            grip: None,
            active: HashMap::new(),
            frozen: HashMap::new(),
            ground: HashMap::new(),
            acc: 0.0,
            cost: 0.0,
            step_ms: 0.0,
        }
    }

    /// Ragdolls moving now.
    pub fn moving(&self) -> usize {
        self.active.len()
    }

    /// Whether actor `id` lies as a ragdoll (moving or frozen).
    pub fn has(&self, id: u32) -> bool {
        self.active.contains_key(&id) || self.frozen.contains_key(&id)
    }

    /// Starts actor `id`'s ragdoll from its bones' world matrices `bones` (game units, by
    /// bone index), every body moving at `velocity` (game units a second), against the
    /// ground triangles `ground` (game units) around it. Returns the bodies made.
    pub fn spawn(&mut self, id: u32, def: &RagdollDef, bones: &[Mat4], velocity: Vec3, ground: &[[Vec3; 3]]) -> usize {
        self.spawn_hit(id, def, bones, velocity, ground, None, Vec3::ZERO)
    }

    /// [`RagdollWorld::spawn`] with the killing hit's shove `shove` on the body nearest
    /// bone `hit_bone` (the others get [`SHOVE_REST`] of it).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_hit(&mut self, id: u32, def: &RagdollDef, bones: &[Mat4], velocity: Vec3, ground: &[[Vec3; 3]], hit_bone: Option<usize>, shove: Vec3) -> usize {
        self.remove(id);
        // The body the hit struck: the one nearest the struck bone.
        let struck = hit_bone.and_then(|hb| bones.get(hb)).map(|m| m.w_axis.truncate()).and_then(|at| {
            def.bodies
                .iter()
                .enumerate()
                .filter_map(|(k, b)| Some((k, (bones.get(b.bone)?.w_axis.truncate() - at).length())))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|x| x.0)
        });
        // Prefer a resting body to one still falling. Never evict a held body.
        while self.active.len() >= MAX_ACTIVE {
            let full = self.active.len() >= MOST_ACTIVE;
            let Some(&old) = self.active.iter()
                .filter(|(id, a)| Some(**id) != self.gripping() && (full || a.landed.is_some() || a.settling.is_some()))
                .max_by(|a, b| (a.1.landed.is_some() || a.1.settling.is_some()).cmp(&(b.1.landed.is_some() || b.1.settling.is_some()))
                    .then_with(|| a.1.calm.total_cmp(&b.1.calm))
                    .then_with(|| a.1.age.total_cmp(&b.1.age))
                    .then_with(|| a.0.cmp(b.0)))
                .map(|(k, _)| k) else { break };
            self.freeze(old);
        }
        // Each patch belongs to one fall. Overlapping copies of a floor must
        // never apply duplicate contacts or support a neighbour on a different deck.
        let slot = (0..MOST_ACTIVE).find(|s| !self.active.values().any(|a| a.slot == *s)).unwrap();
        let body_group = Group::from_bits_truncate(1 << (2 * slot));
        let ground_group = Group::from_bits_truncate(2 << (2 * slot));
        let mut handles = Vec::new();
        let mut by_def = vec![None; def.bodies.len()];
        let mut damping = Vec::new();
        for (k, b) in def.bodies.iter().enumerate() {
            let vk = velocity + if Some(k) == struck { shove } else { shove * SHOVE_REST };
            let v = Vector::new(vk.x * K, vk.y * K, vk.z * K);
            let Some(bone_m) = bones.get(b.bone) else { continue };
            let body_m = *bone_m * b.frame.mat4();
            let scale = body_m.x_axis.truncate().length();
            if !scale.is_finite() || scale <= 1e-6 { continue; }
            let Some(pose) = pose_of(&body_m) else { continue };
            // Rapier keeps only the rigid pose. Keep the discarded scale in the skinning
            // transform and apply it to the physics shapes and anchors in metres.
            let bone_from_body = mat_of(&pose).inverse() * *bone_m;
            let metres = scale * K;
            let rb = RigidBodyBuilder::dynamic()
                .pose(pose)
                .linvel(v)
                .linear_damping(b.linear_damping.clamp(0.0, 10.0))
                .angular_damping(b.angular_damping.clamp(0.0, 10.0).max(0.5))
                .user_data(mark(slot, k))
                .build();
            let h = self.w.insert_body(rb);
            let shapes = body_shapes(b, metres);
            let n = b.shapes.len().max(1) as f32;
            for (local, shape) in shapes {
                let c = ColliderBuilder::new(shape)
                    .position(local)
                    .mass(b.mass.max(0.1) / n)
                    .friction(b.friction.clamp(0.0, MAX_FRICTION))
                    // None, as NVForever's fnv-phys: the stored 0.8 to 0.9 threw corpses up again.
                    .restitution(0.0)
                    // The ground, and those of its own bodies it may meet (`Meets`).
                    .collision_groups(InteractionGroups::new(body_group, ground_group | body_group, InteractionTestMode::And))
                    .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS)
                    .build();
                self.w.insert_collider(c, Some(h));
            }
            if let Some(t) = b.inertia {
                set_inertia(&mut self.w, h, t.map(|v| v * metres * metres));
            }
            by_def[k] = Some((h, metres));
            handles.push((b.bone, h, bone_from_body));
            damping.push((b.linear_damping.clamp(0.0, 10.0), b.angular_damping.clamp(0.0, 10.0).max(0.5)));
        }
        for j in &def.joints {
            let (Some((ha, a)), Some((hb, b))) = (by_def[j.a], by_def[j.b]) else { continue };
            self.w.insert_impulse_joint(hb, ha, soft(joint(j, [a, b])));
            for c in cone_joints(j, [a, b]).into_iter().map(soft) {
                self.w.insert_impulse_joint(hb, ha, c);
            }
        }
        // The ground near it: one triangle mesh.
        if ground.len() >= 1 {
            let verts: Vec<Vector> = ground.iter().flat_map(|t| t.iter().map(|p| Vector::new(p.x * K, p.y * K, p.z * K))).collect();
            let idx: Vec<[u32; 3]> = (0..ground.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
            if let Ok(mesh) = SharedShape::trimesh(verts, idx) {
                let g = self.w.insert_collider(ColliderBuilder::new(mesh).friction(0.8).collision_groups(InteractionGroups::new(ground_group, body_group, InteractionTestMode::And)).build(), None);
                self.ground.insert(id, g);
            }
        }
        let n = handles.len();
        let marks = handles.iter().map(|(_, h, _)| self.body_at(*h)).collect();
        // Those that may meet, and are apart now.
        let order: Vec<Option<RigidBodyHandle>> = by_def.iter().map(|b| b.map(|b| b.0)).collect();
        let may = def.meets.get().map_or(&[][..], |m| m);
        let waits = (0..may.len()).flat_map(|i| (i + 1..may.len()).filter(move |&j| may[i] & 1 << j != 0).map(move |j| (i, j))).filter(|&(i, j)| order[i].is_some() && order[j].is_some()).collect();
        let meets = vec![0; may.len()];
        self.active.insert(id, Active { slot, meets, waits, order, bodies: handles, age: 0.0, marks, window: 0.0, calm: 0.0, settling: None, landed: None, stood: 0.0, damping });
        let stood = self.height_of(id);
        if let Some(a) = self.active.get_mut(&id) {
            a.stood = stood;
        }
        self.part_ways(id);
        n
    }

    /// The pairs of ragdoll `id` that have come apart meet from now on.
    fn part_ways(&mut self, id: u32) {
        let Some(a) = self.active.get_mut(&id).filter(|a| !a.waits.is_empty()) else { return };
        let shapes: Vec<Vec<(Pose, SharedShape)>> = a
            .order
            .iter()
            .map(|h| {
                let of = h.and_then(|h| self.w.bodies.get(h));
                of.map_or(Vec::new(), |b| b.colliders().iter().filter_map(|&c| self.w.colliders.get(c)).map(|c| (*b.position() * *c.position_wrt_parent().unwrap_or(&Pose::IDENTITY), c.shared_shape().clone())).collect())
            })
            .collect();
        let meets = &mut a.meets;
        a.waits.retain(|&(i, j)| {
            let far = apart(&shapes[i], &shapes[j], SELF_COLLISION_GAP * K);
            if far {
                meets[i] |= 1 << j;
                meets[j] |= 1 << i;
            }
            !far
        });
    }

    /// A body's place and turn (game units).
    fn body_at(&self, h: RigidBodyHandle) -> (Vec3, Quat) {
        match self.w.bodies.get(h) {
            Some(b) => {
                let p = b.position();
                (Vec3::new(p.translation.x / K, p.translation.y / K, p.translation.z / K), Quat::from_xyzw(p.rotation.x, p.rotation.y, p.rotation.z, p.rotation.w))
            }
            None => (Vec3::ZERO, Quat::IDENTITY),
        }
    }

    /// How high ragdoll `id`'s weight is over its lowest body, game units.
    fn height_of(&self, id: u32) -> f32 {
        let Some(a) = self.active.get(&id) else { return 0.0 };
        let (mut sum, mut mass, mut low) = (0.0, 0.0, f32::MAX);
        for b in a.bodies.iter().filter_map(|(_, h, _)| self.w.bodies.get(*h)) {
            let z = b.center_of_mass().z / K;
            sum += z * b.mass();
            mass += b.mass();
            low = low.min(z);
        }
        if mass > 0.0 { sum / mass - low } else { 0.0 }
    }

    /// Moves the moving ragdolls on by `dt` seconds (fixed steps) and freezes those at rest.
    pub fn update(&mut self, dt: f32) {
        self.step_ms = 0.0;
        if self.active.is_empty() {
            self.acc = 0.0;
            return;
        }
        // The worker can miss frames. Count only simulated time toward
        // settling, otherwise a backlog can freeze a body in mid-air.
        // Keep one fractional tick of backlog across dispatches.
        let dt = dt.max(0.0);
        let cap = if dt > HITCH { STEP * MAX_STEPS as f32 } else { 6.0 * MAX_H + STEP };
        self.acc = (self.acc + dt).min(cap);
        let (steps, h) = plan_steps(self.acc, self.cost);
        let mut simulated = 0.0;
        for _ in 0..steps {
            self.acc = (self.acc - h).max(0.0);
            simulated += h;
            let t = std::time::Instant::now();
            self.w.integration_parameters.dt = h;
            self.drive(h);
            let from = places(&self.w, self.active.values().flat_map(|a| a.bodies.iter().map(|b| b.1)));
            let mut meets = Meets([None; MOST_ACTIVE]);
            for a in self.active.values() {
                meets.0[a.slot] = Some(&a.meets);
            }
            self.w.step_with_events(&meets, &());
            self.hold_speeds();
            // Its own ground, no other's: a patch belongs to one fall.
            for (id, a) in &self.active {
                if let Some(&g) = self.ground.get(id) {
                    let own: Vec<_> = from.iter().copied().filter(|(h, _)| a.bodies.iter().any(|b| b.1 == *h)).collect();
                    hold_back(&mut self.w, &own, || std::iter::once(g));
                }
            }
            let took = t.elapsed().as_secs_f32() * 1000.0;
            self.cost += (took - self.cost) * 0.3;
            self.step_ms = self.step_ms.max(took);
        }
        self.w.integration_parameters.dt = STEP;
        // What was too little for a step is kept across dispatches.
        self.acc = self.acc.min(MAX_H);
        if simulated == 0.0 { return; }
        let mut done = Vec::new();
        let ids: Vec<u32> = self.active.keys().copied().collect();
        for &id in &ids {
            self.part_ways(id);
        }
        for id in ids {
            let Some(a) = self.active.get(&id) else { continue };
            let (age, window) = (a.age + simulated, a.window + simulated);
            // The bones' net motion over the window just ended.
            let mut calm_now = None;
            let mut quiet = false;
            let mut whole = None;
            if window >= CALM_WINDOW {
                let now: Vec<(Vec3, Quat)> = a.bodies.iter().map(|(_, h, _)| self.body_at(*h)).collect();
                let (mut fast, mut spin) = (0.0f32, 0.0f32);
                for (p, q) in now.iter().zip(&a.marks) {
                    fast = fast.max((p.0 - q.0).length() / window);
                    spin = spin.max(p.1.angle_between(q.1) / window);
                }
                let mut moved = (Vec3::ZERO, 0.0f32);
                for ((_, h, _), (p, q)) in a.bodies.iter().zip(now.iter().zip(&a.marks)) {
                    let mass = self.w.bodies.get(*h).map_or(0.0, |b| b.mass());
                    moved = (moved.0 + (p.0 - q.0) * mass, moved.1 + mass);
                }
                whole = Some(moved.0.length() / moved.1.max(1e-3) / window);
                calm_now = Some((fast < CALM_SPEED && spin < CALM_SPIN, now));
                quiet = fast < CALM_SPEED * 0.25 && spin < CALM_SPIN * 0.25;
            }
            let held = self.grip.as_ref().is_some_and(|g| g.id == id);
            let height = if whole.is_some() { self.height_of(id) } else { 0.0 };
            let a = self.active.get_mut(&id).unwrap();
            a.age = if held { age.min(1.0) } else { age };
            a.window = window;
            if let Some((calm, now)) = calm_now {
                a.calm = if calm && !held { a.calm + window } else { 0.0 };
                a.marks = now;
                a.window = 0.0;
            }
            if let Some(speed) = whole {
                if held || speed > 2.0 * LANDED_SPEED {
                    a.landed = None;
                } else if a.landed.is_none() && speed < LANDED_SPEED && a.age > 2.0 * CALM_WINDOW && (height < LOW.max(a.stood * LOW_SHARE) || a.age > LEANING) {
                    a.landed = Some(a.age);
                }
            }
            let down = a.landed.map_or(0.0, |t| ((a.age - t) / LANDED_TIME).clamp(0.0, 1.0));
            // Calm long enough (or nearly still), down for a while, or old: the motion dies out, then it is
            // frozen.
            if a.settling.is_none() && ((a.calm >= CALM_TIME && a.age > 1.0) || down >= 1.0 || a.age > MAX_SECONDS - SETTLE) {
                if quiet && a.calm >= CALM_TIME {
                    done.push(id);
                    continue;
                }
                a.settling = Some(a.age);
            }
            let k = a.settling.map_or(0.0, |t0| ((a.age - t0) / SETTLE).clamp(0.0, 1.0));
            if k >= 1.0 {
                done.push(id);
                continue;
            }
            let more = (12.0 * k).max(LANDED_DAMPING * down);
            for (&(_, h, _), &(lin, ang)) in a.bodies.iter().zip(&a.damping) {
                if let Some(b) = self.w.bodies.get_mut(h) {
                    let more = if b.linvel().z < -DROPPING { 0.0 } else { more };
                    b.set_linear_damping(lin + more);
                    b.set_angular_damping(ang + more);
                }
            }
        }
        for id in done {
            self.freeze(id);
        }
    }

    /// No body flies or spins faster than anything falls: what is, a joint or the ground threw.
    fn hold_speeds(&mut self) {
        for &(_, h, _) in self.active.values().flat_map(|a| &a.bodies) {
            let Some(b) = self.w.bodies.get_mut(h) else { continue };
            let (v, s) = (b.linvel(), b.angvel());
            if v.length_squared() > (FASTEST * K).powi(2) {
                b.set_linvel(v.clamp_length_max(FASTEST * K), true);
            }
            if s.length_squared() > FASTEST_SPIN * FASTEST_SPIN {
                b.set_angvel(s.clamp_length_max(FASTEST_SPIN), true);
            }
        }
    }

    /// Whether ragdoll `id` is moving now (its bodies are in the world).
    pub fn is_active(&self, id: u32) -> bool {
        self.active.contains_key(&id)
    }

    /// Whether ragdoll `id` lies frozen.
    pub fn is_frozen(&self, id: u32) -> bool {
        self.frozen.contains_key(&id)
    }

    /// Ragdoll `id` moving, started again from `bones` if it lay still; true when it moves.
    fn thaw(&mut self, id: u32, def: &RagdollDef, bones: &[Mat4], ground: &[[Vec3; 3]]) -> bool {
        if self.active.contains_key(&id) {
            self.stir(id);
            return true;
        }
        // Without ground it would fall through the world: asked again with it.
        if bones.is_empty() || ground.is_empty() {
            return false;
        }
        self.spawn_hit(id, def, bones, Vec3::ZERO, ground, None, Vec3::ZERO) > 0
    }

    /// A moving ragdoll disturbed: its motion is not damped out as if at rest.
    fn stir(&mut self, id: u32) {
        let Some(a) = self.active.get_mut(&id) else { return };
        a.age = a.age.min(1.0);
        a.calm = 0.0;
        a.settling = None;
        a.landed = None;
        let bodies: Vec<(RigidBodyHandle, (f32, f32))> = a.bodies.iter().zip(&a.damping).map(|((_, h, _), d)| (*h, *d)).collect();
        for (h, (lin, ang)) in bodies {
            if let Some(b) = self.w.bodies.get_mut(h) {
                b.set_linear_damping(lin);
                b.set_angular_damping(ang);
                b.wake_up(true);
            }
        }
    }

    /// The player walking into a corpse: the bodies near the point touched are brought up
    /// to the push's speed along it (a corpse is dragged, not thrown).
    pub fn push(&mut self, p: &PushRequest) -> bool {
        if !self.thaw(p.id, &p.def, &p.bones, &p.ground) {
            return false;
        }
        self.contact(p.id, p.at, p.vel, p.radius)
    }

    /// fallout/ai/actor_o2_nood_variant.cpp @fnv 0x00c7b6a0 resets the
    /// controller timer on explicit activation. A walking contact is only a
    /// velocity correction. Never restart the expiry clock for passive contact.
    pub fn contact(&mut self, id: u32, point: Vec3, vel: Vec3, radius: f32) -> bool {
        let Some(a) = self.active.get(&id) else { return false };
        if a.settling.is_some() { return false; }
        let dir = Vec3::new(vel.x, vel.y, 0.0).normalize_or_zero();
        let want = Vec3::new(vel.x, vel.y, 0.0).length();
        for &(_, h, _) in &a.bodies {
            let at = self.body_at(h).0;
            if (at - point).length() > radius {
                continue;
            }
            let Some(b) = self.w.bodies.get_mut(h) else { continue };
            let lin = b.linvel();
            let mut now = Vec3::new(lin.x / K, lin.y / K, lin.z / K);
            let along = now.dot(dir);
            if along < want {
                now += dir * (want - along);
            }
            if vel.z > 0.0 {
                now.z = now.z.max(vel.z);
            }
            if along >= want && (vel.z <= 0.0 || lin.z >= vel.z * K) { continue; }
            b.set_linvel(Vector::new(now.x * K, now.y * K, now.z * K), true);
        }
        true
    }

    /// Takes hold of the body nearest the point asked; its mass.
    pub fn grab(&mut self, g: &GrabRequest, params: loose::HoldParams) -> Option<f32> {
        self.release(None);
        if !self.thaw(g.id, &g.def, &g.bones, &g.ground) {
            return None;
        }
        let a = self.active.get(&g.id)?;
        let body = a.bodies.iter().map(|(_, h, _)| *h).min_by(|x, y| (self.body_at(*x).0 - g.at).length().total_cmp(&(self.body_at(*y).0 - g.at).length()))?;
        let b = self.w.bodies.get(body)?;
        let pose = *b.position();
        let local = pose.rotation.inverse() * (Vector::new(g.at.x * K, g.at.y * K, g.at.z * K) - pose.translation);
        // The whole corpse is dragged by the body: its mass is the ragdoll's.
        let mass: f32 = a.bodies.iter().filter_map(|(_, h, _)| self.w.bodies.get(*h)).map(|b| b.mass()).sum::<f32>().max(1.0);
        self.grip = Some(Grip { id: g.id, body, local, mass, target: g.at, params });
        Some(mass)
    }

    /// Where the held body's grip point is wanted.
    pub fn set_grip_target(&mut self, at: Vec3) {
        if let Some(g) = self.grip.as_mut() {
            if at.is_finite() {
                g.target = at;
            }
        }
    }

    /// The ragdoll held, if any.
    pub fn gripping(&self) -> Option<u32> {
        self.grip.as_ref().map(|g| g.id)
    }

    /// The held body's grip point now (game units).
    pub fn grip_point(&self) -> Option<Vec3> {
        let g = self.grip.as_ref()?;
        let p = self.w.bodies.get(g.body)?.position();
        let q = p.rotation * g.local + p.translation;
        Some(Vec3::new(q.x / K, q.y / K, q.z / K))
    }

    /// Lets go; with a direction the whole corpse flies off along it, slower the heavier.
    pub fn release(&mut self, throw: Option<Vec3>) {
        let Some(g) = self.grip.take() else { return };
        let Some(d) = throw.map(|d| d.normalize_or_zero()).filter(|d| *d != Vec3::ZERO) else { return };
        let speed = (loose::THROW_IMPULSE / g.mass.max(1.0)).min(loose::THROW_MAX_SPEED * 0.5);
        let Some(a) = self.active.get(&g.id) else { return };
        let hs: Vec<RigidBodyHandle> = a.bodies.iter().map(|(_, h, _)| *h).collect();
        for h in hs {
            if let Some(b) = self.w.bodies.get_mut(h) {
                let v = d * speed;
                b.set_linvel(Vector::new(v.x * K, v.y * K, v.z * K), true);
            }
        }
    }

    /// One step's drive of the held body: its grip point closes on the target (the hold of
    /// `loose`), the corpse following by its joints.
    fn drive(&mut self, tick: f32) {
        let Some(g) = self.grip.as_ref() else { return };
        if !self.active.contains_key(&g.id) {
            self.grip = None;
            return;
        }
        let up = -self.w.gravity * tick;
        let (local, target, mass, p, h) = (g.local, g.target, g.mass, g.params, g.body);
        let Some(body) = self.w.bodies.get_mut(h) else {
            self.grip = None;
            return;
        };
        let pose = *body.position();
        let at = pose.rotation * local + pose.translation;
        let gap = Vector::new(target.x * K, target.y * K, target.z * K) - at;
        let want = (gap * p.stiffness).clamp_length_max(p.max_speed * 0.5 * K);
        let now = body.linvel();
        let max_dv = p.max_force / mass.max(1e-3) * tick * K;
        let vel = now + (want - now).clamp_length_max(max_dv) + up;
        if vel.is_finite() {
            body.set_linvel(vel, true);
        }
        let spin = body.angvel() * p.spin_kept.clamp(0.0, 1.0).powf(tick);
        body.set_angvel(spin, true);
    }

    /// Actor `id`'s bones that have bodies, in the world (moving or frozen).
    pub fn poses(&self, id: u32) -> Option<BonePoses> {
        if let Some(p) = self.frozen.get(&id) {
            return Some(p.clone());
        }
        let a = self.active.get(&id)?;
        Some(a.bodies.iter().filter_map(|(bone, h, bone_from_body)| Some((*bone, mat_of(self.w.bodies.get(*h)?.position()) * *bone_from_body))).collect())
    }

    /// Give the renderer moving poses and transfer each final pose once.
    /// A later push or grab supplies the renderer's saved bones to thaw().
    pub fn publish(&mut self, mut emit: impl FnMut(u32, BonePoses)) {
        for &id in self.active.keys() {
            if let Some(pose) = self.poses(id) {
                emit(id, pose);
            }
        }
        for (id, pose) in self.frozen.drain() {
            emit(id, pose);
        }
    }

    /// Keeps actor `id`'s pose and takes its bodies out of the world.
    pub fn freeze(&mut self, id: u32) {
        if let Some(p) = self.poses(id) {
            if self.active.contains_key(&id) {
                self.frozen.insert(id, p);
            }
        }
        self.drop_bodies(id);
    }

    fn drop_bodies(&mut self, id: u32) {
        if self.gripping() == Some(id) {
            self.grip = None;
        }
        if let Some(a) = self.active.remove(&id) {
            for (_, h, _) in a.bodies {
                self.w.remove_body(h);
            }
        }
        if let Some(g) = self.ground.remove(&id) {
            self.w.remove_collider(g);
        }
    }

    /// Forgets actor `id`'s ragdoll (moving or frozen).
    pub fn remove(&mut self, id: u32) {
        self.drop_bodies(id);
        self.frozen.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three rods in a row, each hanging from the one before, the third bent back over the first.
    fn bent() -> (RagdollDef, Vec<Mat4>, Vec<Mat4>) {
        let body = |k: usize| format!("body {k} 10 0.5 0.8 0 0.1 0 0 0 1 0 0 0 1 0 0 0 1\nshape capsule 0 0 0 1 0 0 0 1 0 0 0 1 4 0 0 26 0 0 4\n");
        let def = RagdollDef::parse(&format!("{}{}{}joint 1 0 0 0 0 30 0 0 ball\njoint 2 1 0 0 0 30 0 0 ball\n", body(0), body(1), body(2)));
        let at = |x: f32, y: f32, turn: f32| Mat4::from_rotation_translation(Quat::from_rotation_z(turn), Vec3::new(x, y, 60.0));
        let straight = vec![at(0.0, 0.0, 0.0), at(30.0, 0.0, 0.0), at(60.0, 0.0, 0.0)];
        // Out, a short way across, and back along the first: its rod lies in the first one's.
        let folded = vec![at(0.0, 0.0, 0.0), at(30.0, 0.0, 3.05), at(30.0 + 30.0 * 3.05f32.cos(), 30.0 * 3.05f32.sin(), 0.05)];
        (def, straight, folded)
    }

    #[test]
    fn limbs_meet_one_another_once_they_are_apart() {
        let (def, straight, folded) = bent();
        def.learn(&straight);
        assert_eq!(def.meets.get().unwrap(), &[0b100, 0, 0b001], "the first and the third; those joined never do");
        assert!(def.pressed(&folded) > 1.0 && def.pressed(&straight) == 0.0);
        let ground = [[Vec3::new(-900.0, -900.0, 0.0), Vec3::new(900.0, -900.0, 0.0), Vec3::new(0.0, 900.0, 0.0)]];
        // In one another as it starts: they wait, and nothing is thrown.
        let mut w = RagdollWorld::new();
        w.spawn(1, &def, &folded, Vec3::ZERO, &ground);
        assert_eq!((w.active[&1].waits.len(), w.active[&1].meets[0]), (1, 0));
        w.update(1.0 / 30.0);
        for &(_, h, _) in &w.active[&1].bodies {
            assert!(w.w.bodies[h].linvel().length() < 120.0 * K, "{:?}", w.w.bodies[h].linvel());
        }
        // Apart as it starts: they meet from the first step, and lie beside each other.
        let mut w = RagdollWorld::new();
        w.spawn(1, &def, &straight, Vec3::ZERO, &ground);
        assert_eq!((w.active[&1].waits.len(), w.active[&1].meets[0]), (0, 0b100));
        let ends = [w.active[&1].bodies[0].1, w.active[&1].bodies[2].1];
        w.w.bodies[ends[1]].set_linvel(Vector::new(-300.0 * K, 60.0 * K, 0.0), true);
        while w.moving() > 0 {
            w.update(1.0 / 30.0);
        }
        let mut lies = vec![Mat4::IDENTITY; 3];
        for (b, m) in w.poses(1).unwrap() {
            lies[b] = m;
        }
        assert!(def.pressed(&lies) < 0.5, "{}", def.pressed(&lies));
    }

    #[test]
    fn no_limb_flies_off_faster_than_anything_falls() {
        let (def, straight, _) = bent();
        let mut w = RagdollWorld::new();
        w.spawn(1, &def, &straight, Vec3::ZERO, &[]);
        let h = w.active[&1].bodies[2].1;
        w.w.bodies[h].set_linvel(Vector::new(0.0, 9000.0 * K, 0.0), true);
        w.w.bodies[h].set_angvel(Vector::new(0.0, 0.0, 400.0), true);
        w.update(1.0 / 60.0 + 1e-4);
        for &(_, h, _) in &w.active[&1].bodies {
            assert!(w.w.bodies[h].linvel().length() <= FASTEST * K * 1.001 && w.w.bodies[h].angvel().length() <= FASTEST_SPIN * 1.001);
        }
    }

    #[test]
    fn those_still_falling_are_not_stopped_in_the_air_for_another() {
        let (def, straight, _) = bent();
        let mut w = RagdollWorld::new();
        for id in 0..MOST_ACTIVE as u32 {
            w.spawn(id, &def, &straight, Vec3::ZERO, &[]);
        }
        assert_eq!(w.moving(), MOST_ACTIVE);
        // More than the most: the first goes; and one that is down goes before those that fall.
        w.active.get_mut(&3).unwrap().landed = Some(0.5);
        w.spawn(99, &def, &straight, Vec3::ZERO, &[]);
        assert!(!w.is_active(3) && w.moving() < MOST_ACTIVE + 1 && w.is_active(5));
    }

    const TWO: &str = "body 0 10 0.5 0.1 0 0.1 0 0 0 1 0 0 0 1 0 0 0 1\n\
shape capsule 0 0 0 1 0 0 0 1 0 0 0 1 0 0 0 30 0 0 6\n\
body 1 10 0.5 0.1 0 0.1 0 0 0 1 0 0 0 1 0 0 0 1\n\
shape box 0 0 0 1 0 0 0 1 0 0 0 1 15 6 6\n\
joint 1 0 0 0 0 30 0 0 ball\n";

    #[test]
    fn parses_bodies_shapes_and_joints() {
        let d = RagdollDef::parse(TWO);
        assert_eq!(d.bodies.len(), 2);
        assert_eq!(d.bodies[0].shapes.len(), 1);
        assert!(matches!(d.bodies[1].shapes[0].1, ShapeDef::Box(h) if h == [15.0, 6.0, 6.0]));
        assert_eq!((d.joints[0].a, d.joints[0].b, d.joints[0].pivot_b), (1, 0, [30.0, 0.0, 0.0]));
    }

    #[test]
    fn a_body_turns_with_its_stored_inertia_and_keeps_its_mass() {
        let with = TWO.replacen("shape", "inertia 9000 0 0 0 8000 0 0 0 7000\nshape", 1);
        let (plain, d) = (RagdollDef::parse(TWO), RagdollDef::parse(&with));
        assert_eq!((plain.bodies[0].inertia, d.bodies[1].inertia), (None, None));
        let bones = [Mat4::from_translation(Vec3::Z * 100.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let of = |d: &RagdollDef| {
            let mut w = RagdollWorld::new();
            w.spawn_hit(1, d, &bones, Vec3::ZERO, &[], None, Vec3::ZERO);
            w.update(1.0 / 30.0);
            let b = &w.w.bodies[w.active[&1].bodies[0].1];
            let mut m = b.mass_properties().local_mprops.principal_inertia().to_array();
            m.sort_by(f32::total_cmp);
            (b.mass(), m)
        };
        let ((mass, small), (same, turns)) = (of(&plain), of(&d));
        assert!((mass - same).abs() < 1e-3, "{mass} {same}");
        for (v, want) in turns.iter().zip([7000.0, 8000.0, 9000.0]) {
            assert!((v - want * K * K).abs() < 0.01, "{turns:?} (from the shapes {small:?})");
        }
    }

    #[test]
    fn scaled_bones_keep_their_size_and_joint_lengths_when_falling_or_waking() {
        let mut def = RagdollDef::parse(TWO);
        def.bodies[0].frame.t = [4.0, 0.0, 0.0];
        def.joints[0].pivot_b = [26.0, 0.0, 0.0];
        let def = std::sync::Arc::new(def);
        for scale in [0.45, 1.0, 1.7] {
            let mut w = RagdollWorld::new();
            w.w.gravity = Vector::ZERO;
            let actor = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::from_rotation_z(0.8), Vec3::new(1030.0, -500.0, 100.0));
            let bones = [actor, actor * Mat4::from_translation(Vec3::X * 30.0)];
            assert_eq!(w.spawn(7, &def, &bones, Vec3::ZERO, &[]), 2);
            let initial = w.poses(7).unwrap();
            for (bone, pose) in &initial {
                assert!(pose.abs_diff_eq(bones[*bone], 0.001), "standing pose at scale {scale}");
            }
            let h = w.active[&7].bodies[0].1;
            let body = w.w.bodies.get(h).unwrap();
            let collider = w.w.colliders.get(body.colliders()[0]).unwrap();
            let radius = collider.shape().as_capsule().unwrap().radius;
            assert!((radius - 6.0 * scale * K).abs() < 0.0001);
            w.update(0.5);
            w.freeze(7);
            let lying: Vec<Mat4> = w.poses(7).unwrap().into_iter().map(|(_, m)| m).collect();
            assert!(((lying[0].w_axis - lying[1].w_axis).truncate().length() - 30.0 * scale).abs() < 0.1);
            let at = lying[0].w_axis.truncate();
            let ground = vec![[Vec3::new(-2000.0, -2000.0, 0.0), Vec3::new(2000.0, -2000.0, 0.0), Vec3::new(2000.0, 2000.0, 0.0)]];
            w.run_all(vec![Request::Grab(GrabRequest { id: 7, def: def.clone(), bones: lying, ground, at })], 0.0);
            assert_eq!(w.gripping(), Some(7));
            for (_, pose) in w.poses(7).unwrap() {
                assert!((pose.x_axis.truncate().length() - scale).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn a_frozen_corpse_is_woken_by_a_push_and_dragged_by_a_hold() {
        let d = std::sync::Arc::new(RagdollDef::parse(TWO));
        let mut w = RagdollWorld::new();
        let bones = vec![Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0)), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let g = 500.0;
        let ground: Vec<[Vec3; 3]> = vec![[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        w.spawn(7, &d, &bones, Vec3::ZERO, &ground);
        for _ in 0..(MAX_SECONDS * 30.0) as usize + 10 {
            w.update(1.0 / 30.0);
        }
        assert!(w.is_frozen(7) && !w.is_active(7));
        let lying: Vec<Mat4> = {
            let p = w.poses(7).unwrap();
            let mut v = vec![Mat4::IDENTITY; 2];
            for (b, m) in p {
                v[b] = m;
            }
            v
        };
        let x0 = lying[0].w_axis.x;
        let at = lying[0].w_axis.truncate();
        // A push wakes it and moves it along the push.
        let req = PushRequest { id: 7, def: d.clone(), bones: lying.clone(), ground: ground.clone(), at, vel: Vec3::new(120.0, 0.0, 0.0), radius: 80.0 };
        for _ in 0..40 {
            w.run_all(vec![Request::Push(PushRequest { id: 7, def: d.clone(), bones: lying.clone(), ground: ground.clone(), at, vel: req.vel, radius: 80.0 })], 1.0 / 30.0);
        }
        let x1 = w.poses(7).unwrap().iter().find(|(b, _)| *b == 0).unwrap().1.w_axis.x;
        assert!(x1 > x0 + 20.0, "pushed along: {x0} -> {x1}");
        // A hold lifts it toward a target.
        let now: Vec<Mat4> = {
            let p = w.poses(7).unwrap();
            let mut v = vec![Mat4::IDENTITY; 2];
            for (b, m) in p {
                v[b] = m;
            }
            v
        };
        let p0 = now[0].w_axis.truncate();
        w.run_all(vec![Request::Grab(GrabRequest { id: 7, def: d.clone(), bones: now, ground, at: p0 })], 1.0 / 30.0);
        assert_eq!(w.gripping(), Some(7));
        for _ in 0..60 {
            w.run_all(vec![Request::Target(p0 + Vec3::new(0.0, 0.0, 70.0))], 1.0 / 30.0);
        }
        let gp = w.grip_point().unwrap();
        assert!(gp.z > p0.z + 30.0, "held up: {gp}");
        for id in 10..10 + MOST_ACTIVE as u32 {
            w.spawn(id, &d, &bones, Vec3::ZERO, &[]);
        }
        assert!(w.is_active(7) && w.gripping() == Some(7));
        assert_eq!(w.moving(), MOST_ACTIVE);
        w.run_all(vec![Request::Release(None)], 1.0 / 30.0);
        assert!(w.gripping().is_none());
    }

    #[test]
    fn final_pose_is_published_once_even_with_other_bodies_moving() {
        let d = RagdollDef::parse(TWO);
        let bones = [Mat4::from_translation(Vec3::Z * 100.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let mut w = RagdollWorld::new();
        w.spawn(2, &d, &bones, Vec3::ZERO, &[]);
        w.spawn(3, &d, &bones, Vec3::ZERO, &[]);
        w.freeze(2);
        let expected = w.poses(2).unwrap();
        let mut counts = [0; 4];
        for _ in 0..60 {
            w.publish(|id, p| {
                counts[id as usize] += 1;
                if id == 2 { assert_eq!(p, expected); }
            });
        }
        assert_eq!(counts, [0, 0, 1, 60]);
        assert!(!w.has(2));
        w.run_all(vec![Request::Remove(3)], STEP);
        assert_eq!(w.moving(), 0);
        w.publish(|_, _| panic!("stale pose after removal"));
    }

    #[test]
    fn three_frame_dispatch_keeps_time_and_ground_is_private() {
        let d = RagdollDef::parse(TWO);
        let mut w = RagdollWorld::new();
        let bones = [Mat4::from_translation(Vec3::Z * 100.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let floor = [[Vec3::new(-500., -500., 0.), Vec3::new(500., -500., 0.), Vec3::new(0., 500., 0.)]];
        w.spawn(2, &d, &bones, Vec3::ZERO, &floor);
        w.spawn(3, &d, &bones, Vec3::ZERO, &[]);
        for _ in 0..10 { w.update(0.1); }
        assert!((w.active[&3].age - 1.0).abs() < 1e-5);
        assert!(w.poses(3).unwrap()[0].1.w_axis.z < -10.0);
        assert!(w.poses(2).unwrap()[0].1.w_axis.z > 0.0);
        for _ in 0..40 { w.update(0.1); }
        assert_eq!(w.moving(), 0);
    }

    #[test]
    fn missed_frame_is_recovered_by_the_next_job() {
        let d = RagdollDef::parse(TWO);
        let mut w = RagdollWorld::new();
        w.spawn(2, &d, &[Mat4::IDENTITY, Mat4::from_translation(Vec3::X * 30.0)], Vec3::ZERO, &[]);
        w.update(STEP * 4.0);
        w.update(STEP * 2.0);
        assert!((w.active[&2].age - 6.0 * STEP).abs() < 1e-5);
    }

    #[test]
    fn every_other_frame_worker_stays_on_time_and_contact_expires() {
        let d = std::sync::Arc::new(RagdollDef::parse(TWO));
        let mut w = RagdollWorld::new();
        let bones = [Mat4::from_translation(Vec3::Z * 300.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 300.0))];
        w.spawn(2, &d, &bones, Vec3::ZERO, &[]);
        for i in 1..=75 {
            w.contact(2, Vec3::ZERO, Vec3::X, 46.0);
            w.update(4.0 * STEP);
            if i == 15 { assert!((w.active[&2].age - 1.0).abs() < 1e-5); }
        }
        assert!(!w.is_active(2));
        assert!(!w.contact(2, Vec3::ZERO, Vec3::X, 46.0));
        assert_eq!(w.w.bodies.len(), 0);
    }

    #[test]
    fn stalled_worker_does_not_age_a_falling_body_past_its_landing() {
        let d = RagdollDef::parse(TWO);
        let mut w = RagdollWorld::new();
        let bones = [Mat4::from_translation(Vec3::Z * 300.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 300.0))];
        w.spawn(2, &d, &bones, Vec3::ZERO, &[]);
        for _ in 0..8 {
            w.update(1.0);
        }
        assert!(w.is_active(2), "only 24 physics steps ran");
        assert!((w.active[&2].age - 24.0 * STEP).abs() < 1e-5);
    }

    #[test]
    fn a_lagging_worker_keeps_the_fall_on_the_games_time() {
        // The device's dispatches: a job of 6 ticks at 15 ms each spans four 30 Hz frames,
        // so the next one owes 0.133 s. The fall must keep the game's time, as one stepped
        // every 60 Hz tick (bhkWorld::StepSimulation steps up to the frame's marker).
        let d = RagdollDef::parse(TWO);
        let bones = [Mat4::from_translation(Vec3::Z * 2000.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 2000.0))];
        let fall = |dispatch: f32, n: usize| {
            let mut w = RagdollWorld::new();
            w.spawn(2, &d, &bones, Vec3::ZERO, &[]);
            for _ in 0..n {
                w.update(dispatch);
            }
            (w.active[&2].age, 2000.0 - w.poses(2).unwrap()[0].1.w_axis.z)
        };
        let (age_ref, drop_ref) = fall(STEP, 64);
        let (age, drop) = fall(4.0 * STEP + 0.0, 16);
        assert!((age - age_ref).abs() < 1e-4, "on time at 4 ticks a job: {age} vs {age_ref}");
        assert!((drop - drop_ref).abs() < 1.0);
        // Eight frames a job (0.133 s): 6 longer substeps, the same time simulated.
        let (age, drop) = fall(8.0 * STEP, 8);
        assert!((age - age_ref).abs() < 1e-3, "on time at 8 ticks a job: {age} vs {age_ref}");
        // Free fall over 1.07 s: about 0.5 * 9.81 m/s2 * t2 in game units (70 a metre),
        // less the bodies' own damping; the coarser steps stay within a few percent.
        assert!((drop - drop_ref).abs() < drop_ref * 0.05, "drop {drop} vs {drop_ref}");
        assert!(drop_ref > 200.0, "fell {drop_ref}");
        // Was: 3 ticks a job, a third of the time.
        assert!(age > 0.9);
    }

    #[test]
    fn a_step_too_dear_for_the_ticks_is_twice_as_long() {
        // Cheap: ticks. Dear (22 ms a step on the Vita): the same time in half the steps.
        assert_eq!(plan_steps(2.0 * STEP, 3.0), (2, STEP));
        assert_eq!(plan_steps(2.0 * STEP, 22.0), (1, MAX_H));
        assert_eq!(plan_steps(5.0 * STEP, 22.0), (2, MAX_H));
        assert_eq!(plan_steps(STEP, 22.0).0, 0, "kept for the next frame");
        // A quarter of a second behind loses only what is over 0.2 s, and not all but 3 ticks.
        let (n, h) = plan_steps(6.0 * MAX_H + STEP, 3.0);
        assert!((n as f32 * h - 0.2).abs() < 1e-4, "{n} of {h}");
    }

    #[test]
    fn a_body_going_over_slowly_is_not_damped_as_if_it_lay() {
        // A post on its end, a hair off balance: slower than LANDED_SPEED for its first second.
        let d = RagdollDef::parse(TWO);
        let g = 500.0;
        let ground = [[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        let up = Mat4::from_rotation_y(-1.5);
        let first = Mat4::from_translation(Vec3::Z * 12.0) * up;
        let bones = [first, first * Mat4::from_translation(Vec3::new(30.0, 0.0, 0.0))];
        let mut w = RagdollWorld::new();
        w.spawn(7, &d, &bones, Vec3::ZERO, &ground);
        while w.is_active(7) && w.active[&7].age < LEANING - 0.3 {
            w.update(1.0 / 30.0);
            let Some(a) = w.active.get(&7) else { break };
            if a.landed.is_some() {
                assert!(w.height_of(7) < LOW.max(w.active[&7].stood * LOW_SHARE) + 1.0, "down at {}", w.height_of(7));
            }
            for (_, h, _) in &w.active[&7].bodies {
                let b = &w.w.bodies[*h];
                assert!(b.linvel().z >= -DROPPING * 2.0 || b.linear_damping() < 1.0, "damped at {} m/s", b.linvel().z);
            }
        }
    }

    #[test]
    fn a_body_that_is_down_lies_still_soon() {
        let d = RagdollDef::parse(TWO);
        let g = 500.0;
        let ground = [[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        for dispatch in [1.0 / 30.0, 0.12, 0.15] {
            let mut w = RagdollWorld::new();
            w.spawn(7, &d, &[Mat4::from_translation(Vec3::Z * 60.0), Mat4::from_translation(Vec3::new(30.0, 0.0, 60.0))], Vec3::ZERO, &ground);
            let mut t = 0.0;
            while w.is_active(7) {
                // Never at rest by itself: a limb kept twitching.
                let h = w.active[&7].bodies[1].1;
                w.w.bodies.get_mut(h).unwrap().set_angvel(Vector::new(0.0, 0.0, 6.0), true);
                w.update(dispatch);
                t += dispatch;
                assert!(t < 3.5, "still moving after {t} s at {dispatch} s a job");
            }
        }
    }

    #[test]
    fn a_ragdoll_falls_onto_the_ground_and_freezes() {
        let d = RagdollDef::parse(TWO);
        let mut w = RagdollWorld::new();
        let bones = [Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0)), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let g = 500.0;
        let ground = [[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        assert_eq!(w.spawn(7, &d, &bones, Vec3::ZERO, &ground), 2);
        for _ in 0..(MAX_SECONDS * 30.0) as usize + 10 {
            w.update(1.0 / 30.0);
        }
        assert_eq!(w.moving(), 0, "frozen at the latest after MAX_SECONDS");
        let p = w.poses(7).expect("kept");
        for (_, m) in &p {
            let z = m.w_axis.z;
            assert!(z > 0.0 && z < 20.0, "lies on the ground, z {z}");
        }
        // The joint held: the second body's origin stays about 30 units from the first's.
        let d01 = (p[0].1.w_axis - p[1].1.w_axis).truncate().length();
        assert!((d01 - 30.0).abs() < 3.0, "joint length {d01}");
    }
}

/// The cooked gecko's ragdoll held together (stretched limbs, 2026-12-21): how far its joints
/// come apart when it falls and is shot down, as cooked and with its masses made equal.
#[cfg(test)]
mod stretch_tests {
    use super::*;

    fn quat(r: Rotation) -> Quat {
        Quat::from_xyzw(r.x, r.y, r.z, r.w).normalize()
    }

    /// The bodies' world frames with every joint met (each hanging body placed from the
    /// body it hangs from, its joint frames lined up), then the bones under them.
    fn rest_bones(def: &RagdollDef, scale: f32, at: Vec3) -> Vec<Mat4> {
        let mut world: Vec<Option<(Quat, Vec3)>> = vec![None; def.bodies.len()];
        world[0] = Some((Quat::IDENTITY, at));
        for _ in 0..def.joints.len() {
            for j in &def.joints {
                let (Some((rb, tb)), None) = (world[j.b], world[j.a]) else { continue };
                let rel = match &j.kind {
                    JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, .. } => frame(*twist_b, *plane_b).zip(frame(*twist_a, *plane_a)).map(|(fb, fa)| quat(fb) * quat(fa).inverse()),
                    JointKind::Hinge { axis_a, perp_a, axis_b, perp_b, .. } => frame(*axis_b, *perp_b).zip(frame(*axis_a, *perp_a)).map(|(fb, fa)| quat(fb) * quat(fa).inverse()),
                    _ => None,
                }
                .unwrap_or(Quat::IDENTITY);
                let ra = rb * rel;
                let pivot = tb + rb * (Vec3::from(j.pivot_b) * scale);
                world[j.a] = Some((ra, pivot - ra * (Vec3::from(j.pivot_a) * scale)));
            }
        }
        let n = def.bodies.iter().map(|b| b.bone + 1).max().unwrap_or(0);
        let mut bones = vec![Mat4::from_translation(at); n];
        for (b, w) in def.bodies.iter().zip(&world) {
            let (r, t) = w.expect("every body hangs from the root");
            let body = Mat4::from_scale_rotation_translation(Vec3::splat(scale), r, t);
            bones[b.bone] = body * b.frame.mat4().inverse();
        }
        bones
    }

    /// The widest a joint comes apart (game units, its two pivots in the world) while the
    /// ragdoll falls 70 units onto flat ground and settles, shoved at its head as a shot.
    fn widest_gap(def: &RagdollDef, scale: f32, shove: Vec3) -> (f32, usize) {
        let bones = rest_bones(def, scale, Vec3::new(0.0, 0.0, 70.0));
        let g = 3000.0;
        let ground = [[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        let mut w = RagdollWorld::new();
        let head = def.bodies.get(5).map(|b| b.bone);
        assert_eq!(w.spawn_hit(1, def, &bones, Vec3::ZERO, &ground, head, shove), def.bodies.len());
        let gap = |w: &RagdollWorld| -> Vec<f32> {
            let a = &w.active[&1];
            def.joints
                .iter()
                .map(|j| {
                    let (pa, qa) = w.body_at(a.bodies[j.a].1);
                    let (pb, qb) = w.body_at(a.bodies[j.b].1);
                    ((pa + qa * (Vec3::from(j.pivot_a) * scale)) - (pb + qb * (Vec3::from(j.pivot_b) * scale))).length()
                })
                .collect()
        };
        let start = gap(&w).into_iter().fold(0.0f32, f32::max);
        assert!(start < 0.05, "the rest pose meets every joint ({start})");
        let (mut widest, mut at) = (0.0f32, 0);
        for _ in 0..(MAX_SECONDS * 30.0) as usize {
            w.update(1.0 / 30.0);
            if !w.is_active(1) {
                break;
            }
            for (k, d) in gap(&w).into_iter().enumerate() {
                if d > widest {
                    (widest, at) = (d, k);
                }
            }
        }
        (widest, at)
    }

    #[test]
    fn the_cooked_gecko_keeps_its_joints_together() {
        let Ok(dir) = std::env::var("NVV_COOKED") else { return };
        let Ok(text) = std::fs::read_to_string(std::path::Path::new(&dir).join("actors").join("ragdolls").join("6aec09b76c6600bb.txt")) else { return };
        let cooked = RagdollDef::parse(&text);
        let mut even = cooked.clone();
        for b in &mut even.bodies {
            b.mass = 5.0;
        }
        for shove in [Vec3::ZERO, Vec3::new(260.0, 0.0, 30.0)] {
            let (a, ja) = widest_gap(&cooked, 0.8, shove);
            let (b, jb) = widest_gap(&even, 0.8, shove);
            eprintln!("gecko shove {shove}: widest joint gap as cooked {a:.2} units (joint {ja}: {} on {}), masses even {b:.2} (joint {jb})", cooked.joints[ja].a, cooked.joints[ja].b);
            // Measured 2026-12-21: 1.37 / 1.39 units falling, 1.61 / 1.39 shot (joints 10 to
            // 25 units long at scale 0.8). The two 0.1 kg bodies (the cooked Havok masses,
            // bones 15 and 16) do not pull the rig apart: stretched limbs are not the solver's.
            assert!(a < 2.5, "a joint came {a} units apart");
            assert!((a - b).abs() < 1.0, "the 50:1 masses stretch it: {a} against {b}");
        }
    }
}
