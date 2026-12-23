//! What stops a line of sight outdoors, in the cooked collision (the landscape left out).
//! Usage: sight_probe <cooked dir> <world, hex> <x y z> <x y z> (from, to; more pairs may follow)
use glam::Vec3;
use nvv_phys::{CollisionWorld, Space};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n: Vec<f32> = a[2..].iter().map(|s| s.parse().expect("number")).collect();
    let world = u32::from_str_radix(&a[1], 16).expect("world");
    let mut w = CollisionWorld::new(std::path::Path::new(&a[0]), Space::Exterior(world));
    let spawn = |job: Box<dyn FnOnce() + Send>| job();
    for p in n.chunks_exact(6) {
        let (from, to) = (Vec3::new(p[0], p[1], p[2]), Vec3::new(p[3], p[4], p[5]));
        for _ in 0..3 {
            w.update(from, &spawn);
        }
        let hit = w.sight_first(from, to);
        println!("{from} -> {to} ({:.0}): clear {} {}", from.distance(to), w.sight_clear(from, to), hit.map_or(String::new(), |(t, n)| format!("stopped after {:.0} at {}, facing {n}", t * from.distance(to), from.lerp(to, t))));
    }
}
