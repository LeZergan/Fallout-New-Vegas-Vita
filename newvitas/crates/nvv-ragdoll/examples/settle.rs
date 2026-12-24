// SPDX-License-Identifier: GPL-3.0-or-later
//! How a cooked skeleton's ragdoll comes to rest on bumpy ground, stepped at the times a
//! lagging Vita worker gets. Prints the jerking (how often and how hard bones turn back on
//! their own motion) by half second, and the way of each bone after the first second.
//! Usage: settle <cooked dir> <skeleton file (.nvb)>...
use glam::{Mat4, Quat, Vec3};
use nvv_ragdoll::{RagdollDef, RagdollWorld};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    for skel in &a[2..] {
        let sk = nvv_cooked::actors::SkeletonFile::from_bytes(&std::fs::read(dir.join("actors/skeletons").join(skel)).expect("skeleton")).expect("nvb");
        let def = RagdollDef::parse(&std::fs::read_to_string(dir.join("actors/ragdolls").join(skel.replace(".nvb", ".txt"))).expect("ragdoll"));
        let mut world: Vec<Mat4> = Vec::new();
        for b in &sk.bones {
            let q = b.bind.q;
            let l = Mat4::from_scale_rotation_translation(Vec3::splat(b.bind.s), Quat::from_xyzw(q[1], q[2], q[3], q[0]), Vec3::from(b.bind.t));
            world.push(match b.parent { Some(p) if (p as usize) < world.len() => world[p as usize] * l, _ => l });
        }
        let h = |x: f32, y: f32| 9.0 * (x * 0.031).sin() + 7.0 * (y * 0.043).cos() + 0.12 * x;
        let mut ground = Vec::new();
        for i in -14..14 {
            for j in -14..14 {
                let p = |a: i32, b: i32| { let (x, y) = (a as f32 * 32.0, b as f32 * 32.0); Vec3::new(x, y, h(x, y)) };
                ground.push([p(i, j), p(i + 1, j), p(i + 1, j + 1)]);
                ground.push([p(i, j), p(i + 1, j + 1), p(i, j + 1)]);
            }
        }
        // Outdoors the game adds a coarser copy of the land (`ragdoll_ground`).
        if std::env::var("TWO").is_ok() {
            for i in -3..3 {
                for j in -3..3 {
                    let p = |a: i32, b: i32| { let (x, y) = (a as f32 * 90.0, b as f32 * 90.0); Vec3::new(x, y, h(x, y)) };
                    ground.push([p(i, j), p(i + 1, j), p(i + 1, j + 1)]);
                    ground.push([p(i, j), p(i + 1, j + 1), p(i, j + 1)]);
                }
            }
        }
        println!("{skel}: {} bodies, {} joints", def.bodies.len(), def.joints.len());
        for (name, frame) in [("30 fps", 1.0 / 30.0f32), ("lag 0.12 s", 0.12), ("lag 0.15 s", 0.15)] {
            let (mut jerk, mut hard, mut way, mut ends, mut worst) = ([0f32; 10], 0f32, 0f32, Vec::new(), 0f32);
            for turn in 0..6 {
                let at = Mat4::from_rotation_translation(Quat::from_rotation_z(turn as f32 * 1.05), Vec3::new(0.0, 0.0, 14.0));
                let bones: Vec<Mat4> = world.iter().map(|m| at * *m).collect();
                let mut w = RagdollWorld::new();
                w.spawn_hit(1, &def, &bones, Vec3::ZERO, &ground, Some(def.bodies[0].bone), Vec3::new(120.0, 60.0, 40.0));
                let (mut t, mut last, mut dir): (f32, Vec<Vec3>, Vec<Vec3>) = (0.0, Vec::new(), Vec::new());
                while w.moving() > 0 && t < 5.0 {
                    let c = std::time::Instant::now();
                    w.update(frame);
                    worst = worst.max(c.elapsed().as_secs_f32() * 1000.0);
                    t += frame;
                    let now: Vec<Vec3> = w.poses(1).unwrap().iter().map(|p| p.1.w_axis.truncate()).collect();
                    if last.len() == now.len() {
                        let d: Vec<Vec3> = now.iter().zip(&last).map(|(a, b)| *a - *b).collect();
                        if t > 1.0 { way += d.iter().map(|v| v.length()).sum::<f32>() / d.len() as f32 / 6.0; }
                        for (v, was) in d.iter().zip(&dir) {
                            if v.dot(*was) < 0.0 {
                                let j = v.length().min(was.length());
                                jerk[((t * 2.0) as usize).min(9)] += j / d.len() as f32 / 6.0;
                                if t > 1.0 { hard = hard.max(j); }
                            }
                        }
                        dir = d;
                    }
                    last = now;
                }
                ends.push(format!("{t:.1}"));
            }
            println!("  {name:>10}: jerk by half second {} | after 1 s: way {way:.1}, hardest {hard:.1} | still at {} s | worst update {worst:.1} ms", jerk.map(|j| format!("{j:.1}")).join(" "), ends.join(" "));
        }
    }
}
