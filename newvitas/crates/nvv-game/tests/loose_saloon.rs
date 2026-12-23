//! The loose objects of Goodsprings' Prospector Saloon (00106185) against its own cooked
//! collision: what is pushed or knocked comes to rest and stays there. Needs a cook
//! (`NVV_COOKED`); without one it says so and passes nothing off as checked.

use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_game::loose::{fell_out, Leaning, LooseSet};
use nvv_ragdoll::loose::{Form, LooseWorld};
use std::collections::HashMap;

const SALOON: u32 = 0x0010_6185;

struct Room {
    set: LooseSet,
    near: Vec<usize>,
    col: nvv_phys::CollisionWorld,
    phys: LooseWorld,
    /// Those that fell out of the room.
    put_back: Vec<u32>,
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
        Self::of(LooseSet::read(&dir), SALOON)
    }

    fn of(set: LooseSet, cell: u32) -> Option<Room> {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED")?);
        let near: Vec<usize> = (0..set.objs.len()).filter(|&k| set.objs[k].place == Place::Interior(cell) && !set.objs[k].disabled).collect();
        let mut col = nvv_phys::CollisionWorld::new(&dir, nvv_phys::Space::Interior(cell));
        for _ in 0..2 {
            col.update(Vec3::ZERO, &|job| job());
        }
        assert!(cell != SALOON || (col.triangle_count() > 100 && near.len() > 50), "the saloon is in the cook");
        Some(Room { set, near, col, phys: LooseWorld::new(), put_back: Vec::new() })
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
        let (wake, mut fast) = self.set.neighbours(&self.near, None, &|id| Some((self.phys.pose(id)?, self.phys.knock_speed(id)?)));
        for k in wake {
            if self.phys.len() >= nvv_ragdoll::loose::MAX_MOVING {
                fast.push(k);
            } else {
                self.wake(k);
            }
        }
        let lying: Vec<Form> = fast.iter().map(|&k| self.set.form(k)).collect();
        self.phys.set_statics(&lying);
        let rested = self.phys.step(1.0 / 30.0).0;
        for id in self.phys.ids() {
            let (from, at) = (self.set.objs[self.index(id)].pos, self.phys.pose(id).unwrap().w_axis.truncate());
            if fell_out(from, at, None, || !self.col.triangles_in(at - Vec3::new(2.0, 2.0, 6000.0), at + Vec3::new(2.0, 2.0, 0.0)).is_empty()) {
                self.put_back.push(id);
                self.phys.remove(id);
            }
        }
        for id in rested.into_iter().filter(|id| !self.put_back.contains(id)) {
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

/// Rooms all over the game: a few things of each walked into and left alone. All come to rest
/// with some of the room under them (over a railing onto the floor below is no fault), and
/// nothing stirs afterwards; of a hundred at most one is pressed out of its room and put back.
#[test]
#[ignore = "needs a cook: NVV_COOKED=<folder>"]
fn things_all_over_the_game_come_to_rest() {
    let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("NVV_COOKED is not set"));
    let set = LooseSet::read(&dir);
    let mut cells: HashMap<u32, Vec<usize>> = HashMap::new();
    for (k, o) in set.objs.iter().enumerate() {
        if let (Place::Interior(c), false) = (o.place, o.disabled || !set.gives_way(k)) {
            cells.entry(c).or_default().push(k);
        }
    }
    let mut cells: Vec<(u32, Vec<usize>)> = cells.into_iter().filter(|c| c.1.len() >= 10).collect();
    cells.sort_by_key(|c| c.0.wrapping_mul(2_654_435_761));
    cells.truncate(std::env::var("NVV_ROOMS").ok().and_then(|v| v.parse().ok()).unwrap_or(64));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bad = std::sync::Mutex::new(Vec::new());
    let tried = std::sync::atomic::AtomicUsize::new(0);
    let backs = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| loop {
                let Some((cell, list)) = cells.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) else { return };
                let Some(mut r) = Room::of(LooseSet::read(&dir), *cell) else { return };
                if r.col.triangle_count() == 0 {
                    continue;
                }
                for (n, &k) in list.iter().step_by((list.len() / 6).max(1)).take(6).enumerate() {
                    let o = r.set.objs[k].clone();
                    let from = r.pose(k).w_axis.truncate();
                    let d = [Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y][n % 4];
                    let mut w = Walker::new(&r, k, d);
                    for _ in 0..30 {
                        w.step(&mut r, k);
                        r.frame();
                    }
                    // (Nothing moves longer than 8 s by itself.)
                    r.watch(250);
                    let mut late = r.watch(60);
                    // (Something knocked off late may still be rolling: it is given six seconds more.)
                    for _ in 0..3 {
                        if !late.is_empty() {
                            late = r.watch(60);
                        }
                    }
                    let at = r.pose(k).w_axis.truncate();
                    tried.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let lost = at.distance(from) > 20.0 && r.col.triangles_in(at - Vec3::new(2.0, 2.0, 6000.0), at + Vec3::new(2.0, 2.0, 4.0)).is_empty();
                    let back = r.put_back.contains(&o.form_id);
                    if !late.is_empty() || (lost && !back) {
                        let what: Vec<String> = late.iter().map(|(i, p)| format!("{i:08X} {:.1}u {:.2}rad", p.way, p.turned)).collect();
                        bad.lock().unwrap().push(format!("{cell:08X} {:08X} {} ({:.1} kg): {:.0} down, stirring {what:?}", o.form_id, r.set.model(k), o.mass, from.z - at.z));
                    }
                    if back {
                        backs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        println!("{cell:08X} {:08X} {} fell out and was put back", o.form_id, r.set.model(k));
                    }
                    for id in r.phys.ids() {
                        r.phys.remove(id);
                    }
                }
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    let (tried, backs) = (tried.into_inner(), backs.into_inner());
    println!("{tried} things in {} rooms pushed, {backs} put back", cells.len());
    bad.iter().for_each(|b| println!("{b}"));
    assert!(bad.is_empty(), "{} never at rest or fell through", bad.len());
    assert!(backs * 100 <= tried, "{backs} of {tried} pressed out of their rooms");
}

/// For looking into one: `NVV_THING=<cell>:<reference>`, only woken, then walked into each way.
#[test]
#[ignore = "a look at one object, not a check"]
fn look_at_one_thing() {
    let Ok(which) = std::env::var("NVV_THING") else { return };
    let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("NVV_COOKED is not set"));
    for w in which.split(',') {
        let (cell, id) = w.split_once(':').map(|(c, i)| (u32::from_str_radix(c, 16).unwrap(), u32::from_str_radix(i, 16).unwrap())).unwrap();
        for d in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y] {
            let mut r = Room::of(LooseSet::read(&dir), cell).unwrap();
            let k = r.index(id);
            let from = r.pose(k).w_axis.truncate();
            let under = r.col.triangles_in(from - Vec3::new(40.0, 40.0, 400.0), from + Vec3::new(40.0, 40.0, 20.0)).len();
            if d == Vec3::ZERO {
                // What is straight under it: the collision's triangles crossed by a plumb line.
                let mut z: Vec<i32> = r.col.triangles_in(from - Vec3::new(1.0, 1.0, 6000.0), from + Vec3::new(1.0, 1.0, 300.0)).iter().filter_map(|t| {
                    let n = (t[1] - t[0]).cross(t[2] - t[0]);
                    let inside = (0..3).map(|i| (t[(i + 1) % 3] - t[i]).truncate().perp_dot(from.truncate() - t[i].truncate())).collect::<Vec<_>>();
                    (n.z.abs() > 1e-6 && (inside.iter().all(|v| *v >= 0.0) || inside.iter().all(|v| *v <= 0.0))).then(|| (t[0].z - (n.x * (from.x - t[0].x) + n.y * (from.y - t[0].y)) / n.z - from.z) as i32)
                }).collect();
                z.sort();
                let around: Vec<i32> = r.col.triangles_in(from - Vec3::splat(300.0), from + Vec3::splat(300.0)).iter().map(|t| ((t[0].z + t[1].z + t[2].z) / 3.0 - from.z) as i32).collect();
                println!("{id:08X} straight under or over it: {z:?}; {} triangles within 300, heights {:?}..{:?}; {} in the room", around.len(), around.iter().min(), around.iter().max(), r.col.triangle_count());
            }
            r.wake(k);
            let mut walker = Walker::new(&r, k, d);
            let mut line = String::new();
            for n in 0..90 {
                if d != Vec3::ZERO && n < 30 {
                    walker.step(&mut r, k);
                }
                r.frame();
                if n % 10 == 9 {
                    let p = r.pose(k).w_axis.truncate() - from;
                    line += &format!(" ({:.0},{:.0},{:.0})", p.x, p.y, p.z);
                }
            }
            println!("{id:08X} {} at {from:.0} half {:.0?} under {under} dir {d:.0}:{line}", r.set.model(k), r.set.objs[k].half);
        }
    }
}

/// `NVV_PILE=<cell>:<reference>`: walked into, then every second what moves and how fast.
#[test]
#[ignore = "a look at one pile, not a check"]
fn look_at_one_pile() {
    let Ok(which) = std::env::var("NVV_PILE") else { return };
    let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("NVV_COOKED is not set"));
    for w in which.split(',') {
        let (cell, id) = w.split_once(':').map(|(c, i)| (u32::from_str_radix(c, 16).unwrap(), u32::from_str_radix(i, 16).unwrap())).unwrap();
        let mut r = Room::of(LooseSet::read(&dir), cell).unwrap();
        let k = r.index(id);
        println!("== {id:08X} at {:.0}", r.pose(k).w_axis.truncate());
        for &j in &r.near {
            let o = &r.set.objs[j];
            if o.pos.distance(r.set.objs[k].pos) < 60.0 {
                println!("  near {:08X} {} {:.1} kg at {:.1} half {:.1?} fixed {} item {} holdable {}", o.form_id, r.set.model(j), o.mass, o.pos - r.set.objs[k].pos, o.half, o.fixed, o.item, o.holdable);
            }
        }
        for d in [Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y] {
            let mut r = Room::of(LooseSet::read(&dir), cell).unwrap();
            let mut w = Walker::new(&r, k, d);
            for _ in 0..30 {
                w.step(&mut r, k);
                r.frame();
            }
            println!("-- pushed {d:.0}");
            for s in 0..20 {
                let mut top: HashMap<u32, f32> = HashMap::new();
                let mut p: HashMap<u32, Path> = HashMap::new();
                for _ in 0..30 {
                    for (i, q) in r.watch(1) {
                        let e = p.entry(i).or_default();
                        e.way += q.way;
                        e.turned += q.turned;
                    }
                    for i in r.phys.ids() {
                        let v = r.phys.speed(i).unwrap_or(0.0);
                        let e = top.entry(i).or_default();
                        *e = e.max(v);
                    }
                }
                let mut p: Vec<_> = p.into_iter().collect();
                p.sort_by_key(|p| p.0);
                println!("{s:2} s: {}", p.iter().map(|(i, p)| format!("{i:08X} {:.0}u {:.1}r top {:.0} z{:.0}", p.way, p.turned, top.get(i).copied().unwrap_or(0.0), r.pose(r.index(*i)).w_axis.z)).collect::<Vec<_>>().join(" | "));
            }
        }
    }
}
