//! Drops the player's capsule onto an exterior's cooked collision at many frame rates and
//! starting heights and counts where it comes to stand; lists the triangles under the spot.
//! Usage: drop_probe <cooked dir> <worldspace, hex> <x> <y> <z> <land's height>

use glam::{Vec2, Vec3};
use nvv_phys::{Character, CollisionWorld, Space};
use std::collections::BTreeMap;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("number");
    let world = u32::from_str_radix(&a[1], 16).expect("worldspace");
    let (at, land) = (Vec3::new(n(2), n(3), n(4)), n(5));
    let mut w = CollisionWorld::new(std::path::Path::new(&a[0]), Space::Exterior(world));
    let spawn = |job: Box<dyn FnOnce() + Send>| job();
    w.update(at, &spawn);
    w.update(at, &spawn);
    println!("{} triangles, ready {}", w.triangle_count(), w.ready(at));
    let r = Vec3::new(30.0, 30.0, 0.0);
    for t in w.triangles_in(at - r - Vec3::Z * 500.0, at + r + Vec3::Z * 200.0) {
        let nrm = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        let f = |p: Vec3| format!("({:.1}, {:.1}, {:.1})", p.x, p.y, p.z);
        println!("{} {} {}  n ({:.2}, {:.2}, {:.2})", f(t[0]), f(t[1]), f(t[2]), nrm.x, nrm.y, nrm.z);
    }
    let ground = |_: f32, _: f32| Some(land);
    let mut ends: BTreeMap<i32, (u32, String)> = BTreeMap::new();
    for ms in [16.7f32, 25.0, 33.3, 40.0, 50.0, 66.7, 80.0, 100.0] {
        for k in 0..40 {
            let from = at + Vec3::Z * (k as f32 * 0.7);
            let mut c = Character::new(from);
            let mut t = 0.0;
            while t < 4.0 {
                c.step(&mut w, &ground, Vec2::ZERO, false, ms / 1000.0);
                t += ms / 1000.0;
            }
            let e = ends.entry(c.pos.z.round() as i32).or_insert((0, format!("{ms} ms from {:.1}: ({:.0}, {:.0}) on ground {}", from.z, c.pos.x, c.pos.y, c.on_ground)));
            e.0 += 1;
        }
    }
    for (z, (n, first)) in ends {
        println!("ends at {z}: {n} times, first {first}");
    }
}
