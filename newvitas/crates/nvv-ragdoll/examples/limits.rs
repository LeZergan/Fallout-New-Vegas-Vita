// SPDX-License-Identifier: GPL-3.0-or-later
//! How far past its joints' limits a corpse is bent while it falls and as it lies, and how deep
//! its limbs lie in one another, with those that may meet meeting and without (`RagdollDef::learn`).
//! Usage: limits <cooked dir> <skeleton file (.nvb)>...
use glam::{Mat4, Quat, Vec3};
use nvv_ragdoll::{JointKind, RagdollDef, RagdollWorld};

/// Degrees past the limit, one a joint (cone, plane and twist, or a hinge's range: the worst).
fn past(def: &RagdollDef, body: &[Mat4]) -> Vec<f32> {
    let angle = |a: Vec3, b: Vec3| a.normalize().dot(b.normalize()).clamp(-1.0, 1.0).acos();
    let about = |axis: Vec3, from: Vec3, to: Vec3| {
        let flat = |v: Vec3| (v - axis * v.dot(axis)).normalize_or_zero();
        let (f, t) = (flat(from), flat(to));
        axis.dot(f.cross(t)).atan2(f.dot(t))
    };
    let over = |v: f32, lo: f32, hi: f32| (lo - v).max(v - hi).max(0.0);
    def.joints
        .iter()
        .map(|j| {
            let a = |v: [f32; 3]| body[j.a].transform_vector3(Vec3::from(v)).normalize();
            let b = |v: [f32; 3]| body[j.b].transform_vector3(Vec3::from(v)).normalize();
            match &j.kind {
                JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, cone_max, plane_min, plane_max, twist_min, twist_max } => {
                    let (ta, tb) = (a(*twist_a), b(*twist_b));
                    let swing = Quat::from_rotation_arc(tb, ta);
                    let twist = about(ta, swing * b(*plane_b), a(*plane_a));
                    let plane = std::f32::consts::FRAC_PI_2 - angle(ta, b(*plane_b));
                    over(angle(ta, tb), 0.0, *cone_max).max(over(plane, *plane_min, *plane_max)).max(over(twist, *twist_min, *twist_max)).to_degrees()
                }
                JointKind::Hinge { axis_a, perp_a, axis_b, perp_b, limits } => {
                    let ax = b(*axis_b);
                    let off = angle(ax, a(*axis_a));
                    limits.map_or(off, |[lo, hi]| over(about(ax, b(*perp_b), a(*perp_a)), lo, hi).max(off)).to_degrees()
                }
                _ => 0.0,
            }
        })
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    for skel in &a[2..] {
        let sk = nvv_cooked::actors::SkeletonFile::from_bytes(&std::fs::read(dir.join("actors/skeletons").join(skel)).expect("skeleton")).expect("nvb");
        let def = RagdollDef::parse(&std::fs::read_to_string(dir.join("actors/ragdolls").join(skel.replace(".nvb", ".txt"))).expect("ragdoll"));
        // Its limbs through one another, as before 2026-12-26: never told how it stands.
        let bare = def.clone();
        let mut world: Vec<Mat4> = Vec::new();
        for b in &sk.bones {
            let q = b.bind.q;
            let l = Mat4::from_scale_rotation_translation(Vec3::splat(b.bind.s), Quat::from_xyzw(q[1], q[2], q[3], q[0]), Vec3::from(b.bind.t));
            world.push(match b.parent { Some(p) if (p as usize) < world.len() => world[p as usize] * l, _ => l });
        }
        def.learn(&world);
        let h = |x: f32, y: f32| 9.0 * (x * 0.031).sin() + 7.0 * (y * 0.043).cos() + 0.12 * x;
        let mut ground = Vec::new();
        for i in -14..14 {
            for j in -14..14 {
                let p = |a: i32, b: i32| { let (x, y) = (a as f32 * 32.0, b as f32 * 32.0); Vec3::new(x, y, h(x, y)) };
                ground.push([p(i, j), p(i + 1, j), p(i + 1, j + 1)]);
                ground.push([p(i, j), p(i + 1, j + 1), p(i, j + 1)]);
            }
        }
        println!("{skel}: {} bodies ({} with inertia), {} joints", def.bodies.len(), def.bodies.iter().filter(|b| b.inertia.is_some()).count(), def.joints.len());
        for (name, d) in [("through", &bare), ("meeting", &def)] {
            let (mut fall, mut lies, mut bent, mut n, mut time) = (0f32, 0f32, 0usize, 0usize, 0f32);
            let mut worst = vec![0f32; d.joints.len()];
            let (mut deep, mut deepest, mut speed, mut steps, mut spent) = (0f32, 0f32, 0f32, 0u32, 0f32);
            for turn in 0..24 {
                let at = Mat4::from_rotation_translation(Quat::from_rotation_z(turn as f32 * 0.7), Vec3::new(0.0, 0.0, 14.0));
                let bones: Vec<Mat4> = world.iter().map(|m| at * *m).collect();
                let hit = d.bodies[turn % d.bodies.len()].bone;
                let push = 80.0 + 40.0 * (turn % 6) as f32;
                let mut w = RagdollWorld::new();
                w.spawn_hit(1, d, &bones, Vec3::ZERO, &ground, Some(hit), Vec3::new(push, push * 0.5, 40.0));
                let mut last = Vec::new();
                let mut t = 0.0;
                let mut was: Option<Vec<Mat4>> = None;
                while w.moving() > 0 && t < 6.0 {
                    let began = std::time::Instant::now();
                    w.update(1.0 / 30.0);
                    spent += began.elapsed().as_secs_f32() * 1000.0;
                    steps += 2;
                    t += 1.0 / 30.0;
                    let poses: std::collections::HashMap<usize, Mat4> = w.poses(1).unwrap().iter().copied().collect();
                    let body: Vec<Mat4> = d.bodies.iter().map(|b| poses[&b.bone] * b.frame.mat4()).collect();
                    last = past(d, &body);
                    if let Some(was) = &was {
                        speed = was.iter().zip(&body).map(|(a, b)| (a.w_axis - b.w_axis).length() * 30.0).fold(speed, f32::max);
                    }
                    was = Some(body);
                    fall = last.iter().copied().fold(fall, f32::max);
                }
                time += t / 24.0;
                let lying = w.poses(1).unwrap();
                let mut bones = bones.clone();
                for (b, m) in lying {
                    bones[b] = m;
                }
                let press = def.pressed(&bones);
                deep += press / 24.0;
                deepest = deepest.max(press);
                for (k, v) in last.iter().enumerate() {
                    worst[k] = worst[k].max(*v);
                }
                lies = last.iter().copied().fold(lies, f32::max);
                bent += last.iter().filter(|v| **v > 15.0).count();
                n += last.len();
            }
            println!("  {name:>8}: limbs in one another as it lies {deep:.1} units on average, {deepest:.1} at worst; fastest {speed:.0} units a second; {:.3} ms a step", spent / steps as f32);
            println!("  {name:>8}: past a limit by up to {fall:.0} deg falling, {lies:.0} deg as it lies; joints lying over 15 deg past: {bent} of {n}; still after {time:.1} s; worst by joint {:?}", worst.iter().map(|v| v.round() as i32).collect::<Vec<_>>());
        }
    }
}
