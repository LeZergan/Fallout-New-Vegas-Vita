//! The loose objects of Goodsprings' Prospector Saloon (00106185) against its own cooked
//! collision: what is pushed or knocked comes to rest and stays there. Needs a cook
//! (`NVV_COOKED`); without one it says so and passes nothing off as checked.

use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_game::loose::{Leaning, LooseSet};
use nvv_ragdoll::loose::{Form, LooseWorld};
use std::collections::HashMap;

const SALOON: u32 = 0x0010_6185;

struct Room {
    set: LooseSet,
    near: Vec<usize>,
    col: nvv_phys::CollisionWorld,
    phys: LooseWorld,
}

/// How far and how much one object went over a stretch of time.
#[derive(Default, Clone, Copy, Debug)]
struct Path {
    way: f32,
    turned: f32,
}

impl Room {
    fn open() -> Option<Room> {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED")?);
        let set = LooseSet::read(&dir);
        let mut near = Vec::new();
        set.near(Place::Interior(SALOON), Vec3::new(0.0, -200.0, 3500.0), 5000.0, &mut near);
        near.retain(|&k| !set.objs[k].disabled);
        let mut col = nvv_phys::CollisionWorld::new(&dir, nvv_phys::Space::Interior(SALOON));
        for _ in 0..2 {
            col.update(Vec3::ZERO, &|job| job());
        }
        assert!(col.triangle_count() > 100 && near.len() > 50, "the saloon is in the cook");
        Some(Room { set, near, col, phys: LooseWorld::new() })
    }

    fn index(&self, id: u32) -> usize {
        self.near.iter().copied().find(|&k| self.set.objs[k].form_id == id).unwrap()
    }

    fn wake(&mut self, k: usize) {
        self.phys.wake_as(&self.set.form(k));
    }

    fn pose(&self, k: usize) -> Mat4 {
        let o = &self.set.objs[k];
        self.phys.pose(o.form_id).unwrap_or_else(|| o.pose())
    }

    /// One frame as the game's (`World::loose_frame`).
    fn frame(&mut self) {
        let at: Vec<Vec3> = self.phys.ids().iter().filter_map(|i| self.phys.pose(*i)).map(|m| m.w_axis.truncate()).collect();
        if at.iter().any(|p| !self.phys.ground_near(*p, 250.0)) {
            let mut tris = Vec::new();
            for c in &at {
                tris.extend(self.col.triangles_in(*c - Vec3::new(450.0, 450.0, 350.0), *c + Vec3::new(450.0, 450.0, 350.0)));
            }
            self.phys.set_ground_around(&tris, at);
        }
        let (wake, mut fast) = self.set.neighbours(&self.near, None, &|id| Some((self.phys.pose(id)?, self.phys.speed(id)?)));
        for k in wake {
            if self.phys.len() >= nvv_ragdoll::loose::MAX_MOVING {
                fast.push(k);
            } else {
                self.wake(k);
            }
        }
        let lying: Vec<Form> = fast.iter().map(|&k| self.set.form(k)).collect();
        self.phys.set_statics(&lying);
        for id in self.phys.step(1.0 / 30.0).0 {
            let (k, m) = (self.index(id), self.phys.pose(id).unwrap());
            self.set.objs[k].set_pose(&m);
            self.phys.remove(id);
        }
    }

    /// `frames` more: what each object did meanwhile.
    fn watch(&mut self, frames: usize) -> HashMap<u32, Path> {
        let mut out: HashMap<u32, Path> = HashMap::new();
        for _ in 0..frames {
            let was: Vec<Mat4> = self.near.iter().map(|&k| self.pose(k)).collect();
            self.frame();
            for (i, &k) in self.near.iter().enumerate() {
                let m = self.pose(k);
                let (a, b) = (was[i].to_scale_rotation_translation(), m.to_scale_rotation_translation());
                let (way, turned) = (a.2.distance(b.2), a.1.angle_between(b.1));
                if way > 0.02 || turned > 0.002 {
                    let p = out.entry(self.set.objs[k].form_id).or_default();
                    p.way += way;
                    p.turned += turned;
                }
            }
        }
        out
    }
}

/// The player: a capsule that walks at 150 units a second, stands off what it meets and
/// pushes it (`World::loose_push`).
struct Walker {
    feet: Vec3,
    dir: Vec3,
    leaning: Leaning,
}

impl Walker {
    const PACE: f32 = 150.0;

    /// Beside object `k`, walking `dir`.
    fn new(r: &Room, k: usize, dir: Vec3) -> Walker {
        let o = &r.set.objs[k];
        let c = r.pose(k).transform_point3(Vec3::from(o.centre));
        Walker { feet: Vec3::new(c.x, c.y, c.z - 40.0) - dir * (o.radius() + nvv_phys::RADIUS + 10.0), dir, leaning: Leaning::default() }
    }

    fn step(&mut self, r: &mut Room, k: usize) {
        self.leaning.frame(1.0 / 30.0);
        let id = r.set.objs[k].form_id;
        let solid = |r: &Room| {
            let mut out = Vec::new();
            r.set.solids_near(&[k], self.feet, &|o| r.phys.pose(o.form_id).unwrap_or_else(|| o.pose()), None, &mut out);
            out.pop()
        };
        if let Some(s) = solid(r) {
            let gap = s.gap(self.feet, &nvv_phys::SPHERES);
            // Walls aside: only the object holds the walker up.
            self.feet += self.dir * (gap - nvv_phys::RADIUS).clamp(0.0, Self::PACE / 30.0);
            if gap <= nvv_phys::RADIUS + 3.0 {
                if let Some((at, into)) = s.contact(self.feet, &nvv_phys::SPHERES).filter(|c| c.1.dot(self.dir) > 0.0) {
                    if self.leaning.push(id, s.centre, into, Self::PACE) {
                        r.wake(k);
                        r.phys.push(id, at, into, self.dir * Self::PACE);
                    }
                }
            }
        } else {
            self.feet += self.dir * Self::PACE / 30.0;
        }
    }
}

/// Object `id` walked into along `dir` for a second, then left alone: what stirs from five
/// seconds after (a bottle may take a while to topple and roll out), and how far it went.
fn after_push(id: u32, dir: Vec3) -> Option<(HashMap<u32, Path>, usize, f32)> {
    let mut r = Room::open()?;
    let k = r.index(id);
    let from = r.pose(k).w_axis.truncate();
    let mut w = Walker::new(&r, k, dir);
    for _ in 0..45 {
        w.step(&mut r, k);
        r.frame();
    }
    r.watch(150);
    let late = r.watch(150);
    let moved = r.pose(k).w_axis.truncate().distance(from);
    Some((late, r.phys.len(), moved))
}

#[test]
#[ignore = "needs a cook: NVV_COOKED=<folder>"]
fn what_was_pushed_in_the_saloon_comes_to_rest() {
    let mut bad = Vec::new();
    // The barrel by the bar, bottles, glasses and a pitcher on it, a pool ball, the revolver.
    for id in [0x0010_7D2D, 0x0010_7CC0, 0x0010_7CB2, 0x0010_7CE2, 0x0010_7CDD, 0x0010_6643, 0x0010_7D78, 0x0010_7D7A, 0x0010_9013] {
        for (n, dir) in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y].into_iter().enumerate() {
            let Some((late, left, moved)) = after_push(id, dir) else { panic!("NVV_COOKED is not set") };
            println!("{id:08X} dir {n}: still in motion {left}, moved {moved:.0}, stirring {:?}", late.iter().map(|(i, p)| format!("{i:08X} {:.1}u {:.2}rad", p.way, p.turned)).collect::<Vec<_>>());
            if !late.is_empty() || left > 0 {
                bad.push((id, n));
            }
        }
    }
    assert!(bad.is_empty(), "never at rest: {bad:08X?}");
}

/// What the player walks against goes ahead of it, tumbles away or stands still; it does not
/// tremble: never three half seconds in a row in which it moved and got nowhere.
#[test]
#[ignore = "needs a cook: NVV_COOKED=<folder>"]
fn what_is_walked_against_does_not_shake() {
    let mut bad = Vec::new();
    for id in [0x0010_7D2D, 0x0010_9013, 0x0010_872E, 0x0010_8735] {
        for (n, dir) in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y].into_iter().enumerate() {
            let Some(mut r) = Room::open() else { panic!("NVV_COOKED is not set") };
            let k = r.index(id);
            let mut w = Walker::new(&r, k, dir);
            let start = r.pose(k).w_axis.truncate();
            let (mut worst, mut row, mut spans) = (0, 0, Vec::new());
            for s in 0..10 {
                let a = r.pose(k).to_scale_rotation_translation();
                let (mut way, mut turned) = (0.0, 0.0);
                for _ in 0..15 {
                    w.step(&mut r, k);
                    if let Some(p) = r.watch(1).get(&id) {
                        way += p.way;
                        turned += p.turned;
                    }
                }
                let b = r.pose(k).to_scale_rotation_translation();
                let net = a.2.distance(b.2);
                let idle = (way > 6.0 || turned > 0.6) && net < 5.0 && net < way * 0.4;
                row = if idle { row + 1 } else { 0 };
                worst = worst.max(row);
                spans.push(format!("{way:.0}/{net:.0}/{turned:.1}"));
            }
            let got = r.pose(k).w_axis.truncate().distance(start);
            println!("{id:08X} dir {n}: got {got:.0} on; trembled {worst} half seconds; way/net/turn each half second: {}", spans.join(" "));
            if worst > 2 {
                bad.push((id, n));
            }
        }
    }
    assert!(bad.is_empty(), "shakes: {bad:08X?}");
}
