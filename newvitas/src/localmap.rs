//! The Pip-Boy's Local Map: a plan of the ground, floors and walls round the player, drawn
//! from the collision [the original renders the loaded cells from above, three by three
//! outside, the whole place inside: MapMenu::UpdateLocalMap @fnv 0x0079d410]. Ours is drawn
//! once, on a worker, as the page opens.

use glam::{Vec2, Vec3};
use nvv_phys::Mesh;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// Pixels along the picture's side.
pub const SIDE: usize = 512;
/// The most ground shown: half of the three cells' side.
const HALF: f32 = 6144.0;
/// Heights of the landscape taken along a side.
const LAND: usize = 65;
/// Walls are cut this far over the player's feet inside, and nothing over it is drawn.
const CUT: f32 = 90.0;
/// A step in height this large is drawn as an edge.
const EDGE: f32 = 40.0;

/// What the picture is of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub centre: Vec2,
    pub half: f32,
    /// The player's feet.
    pub feet: f32,
    pub inside: bool,
}

/// A picture being drawn.
pub struct Drawing {
    pub area: Area,
    rx: Receiver<Vec<u8>>,
}

impl Drawing {
    /// The picture (RGBA), once it is done.
    pub fn done(&self) -> Option<Vec<u8>> {
        self.rx.try_recv().ok()
    }
}

/// Starts the picture round `feet`: the loaded collision, the landscape's heights by `land`
/// (outside).
pub fn start(meshes: Vec<Arc<Mesh>>, feet: Vec3, inside: bool, land: &dyn Fn(f32, f32) -> Option<f32>) -> Drawing {
    let mut area = Area { centre: feet.truncate(), half: HALF, feet: feet.z, inside };
    if inside {
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for m in &meshes {
            for t in m.triangles() {
                for p in t {
                    lo = lo.min(p.truncate());
                    hi = hi.max(p.truncate());
                }
            }
        }
        if lo.x <= hi.x {
            let half = (hi - lo).max_element() * 0.5 * 1.05;
            // A place larger than the picture: the part round the player.
            if half <= HALF {
                area.centre = (lo + hi) * 0.5;
            }
            area.half = half.clamp(512.0, HALF);
        }
    }
    let mut heights = Vec::new();
    if !inside {
        let step = area.half * 2.0 / (LAND - 1) as f32;
        for y in 0..LAND {
            for x in 0..LAND {
                let at = area.centre + Vec2::new(x as f32 * step - area.half, area.half - y as f32 * step);
                heights.push(land(at.x, at.y).unwrap_or(f32::MIN));
            }
        }
    }
    let (tx, rx) = channel();
    crate::jobs::spawn_first(Box::new(move || {
        let _ = tx.send(picture(&meshes, &heights, area));
    }));
    Drawing { area, rx }
}

/// The picture: white, as strong as each spot is bright.
fn picture(meshes: &[Arc<Mesh>], heights: &[f32], area: Area) -> Vec<u8> {
    let scale = SIDE as f32 / (area.half * 2.0);
    let px = |p: Vec3| Vec3::new((p.x - area.centre.x + area.half) * scale, (area.centre.y + area.half - p.y) * scale, p.z);
    let mut z = vec![f32::MIN; SIDE * SIDE];
    if heights.len() == LAND * LAND {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let f = Vec2::new(x as f32, y as f32) * ((LAND - 1) as f32 / SIDE as f32);
                let (i, j) = (f.x as usize, f.y as usize);
                let (u, v) = (f.x - i as f32, f.y - j as f32);
                let h = |a: usize, b: usize| heights[b.min(LAND - 1) * LAND + a.min(LAND - 1)];
                let near = [h(i, j), h(i + 1, j), h(i, j + 1), h(i + 1, j + 1)];
                if near.iter().all(|h| *h > f32::MIN) {
                    z[y * SIDE + x] = (near[0] * (1.0 - u) + near[1] * u) * (1.0 - v) + (near[2] * (1.0 - u) + near[3] * u) * v;
                }
            }
        }
    }
    let top = if area.inside { area.feet + CUT } else { f32::MAX };
    let mut walls: Vec<(Vec2, Vec2)> = Vec::new();
    for m in meshes {
        for t in m.triangles() {
            let t = t.map(px);
            let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
            if hi.x < 0.0 || hi.y < 0.0 || lo.x >= SIDE as f32 || lo.y >= SIDE as f32 || lo.z > top {
                continue;
            }
            if hi.z > top {
                walls.extend(cut(&t, top));
            }
            fill(&mut z, &t, top);
        }
    }
    let mut out = vec![255u8; SIDE * SIDE * 4];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let at = |dx: usize, dy: usize| z[(y + dy).min(SIDE - 1) * SIDE + (x + dx).min(SIDE - 1)];
            let (h, r, d) = (at(0, 0), at(1, 0), at(0, 1));
            let bright = if h == f32::MIN {
                0.0
            } else {
                let step = |o: f32| if o == f32::MIN { EDGE } else { (o - h).abs() };
                if step(r).max(step(d)) >= EDGE {
                    0.8
                } else {
                    // Lit from the north-west; floors far below the player dimmer.
                    let slope = ((r - h) + (d - h)) * scale;
                    let below = if area.inside { ((area.feet - 64.0 - h) / 512.0).clamp(0.0, 0.7) } else { 0.0 };
                    (0.3 - slope * 0.25).clamp(0.08, 0.6) * (1.0 - below)
                }
            };
            out[(y * SIDE + x) * 4 + 3] = (bright * 255.0) as u8;
        }
    }
    for (a, b) in walls {
        let n = (b - a).abs().max_element().ceil().max(1.0) as usize;
        for k in 0..=n.min(SIDE * 2) {
            let p = a + (b - a) * (k as f32 / n as f32);
            if p.x >= 0.0 && p.y >= 0.0 && p.x < SIDE as f32 && p.y < SIDE as f32 {
                out[(p.y as usize * SIDE + p.x as usize) * 4 + 3] = 255;
            }
        }
    }
    out
}

/// Where the plane at height `top` cuts the triangle.
fn cut(t: &[Vec3; 3], top: f32) -> Option<(Vec2, Vec2)> {
    let mut ends = [Vec2::ZERO; 2];
    let mut n = 0;
    for k in 0..3 {
        let (a, b) = (t[k], t[(k + 1) % 3]);
        if (a.z > top) != (b.z > top) && n < 2 {
            ends[n] = a.lerp(b, (top - a.z) / (b.z - a.z)).truncate();
            n += 1;
        }
    }
    (n == 2).then_some((ends[0], ends[1]))
}

/// The triangle's heights into the picture, the highest kept, none over `top`.
fn fill(z: &mut [f32], t: &[Vec3; 3], top: f32) {
    let [a, b, c] = *t;
    let area = (b - a).truncate().perp_dot((c - a).truncate());
    if area.abs() < 1e-4 {
        return;
    }
    let last = (SIDE - 1) as f32;
    let (x0, x1) = (a.x.min(b.x).min(c.x).clamp(0.0, last) as usize, a.x.max(b.x).max(c.x).clamp(0.0, last) as usize);
    let (y0, y1) = (a.y.min(b.y).min(c.y).clamp(0.0, last) as usize, a.y.max(b.y).max(c.y).clamp(0.0, last) as usize);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let u = (b.truncate() - p).perp_dot(c.truncate() - p) / area;
            let v = (c.truncate() - p).perp_dot(a.truncate() - p) / area;
            let w = 1.0 - u - v;
            if u < 0.0 || v < 0.0 || w < 0.0 {
                continue;
            }
            let h = a.z * u + b.z * v + c.z * w;
            let to = &mut z[y * SIDE + x];
            if h <= top && h > *to {
                *to = h;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A floor with a wall across it: the floor dim, the wall's line bright, outside dark.
    #[test]
    fn a_wall_is_cut_and_the_floor_filled() {
        let f = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let tris = vec![
            [f(-400.0, -400.0, 0.0), f(400.0, -400.0, 0.0), f(400.0, 400.0, 0.0)],
            [f(-400.0, -400.0, 0.0), f(400.0, 400.0, 0.0), f(-400.0, 400.0, 0.0)],
            [f(-400.0, 0.0, 0.0), f(400.0, 0.0, 0.0), f(400.0, 0.0, 300.0)],
            [f(-400.0, 0.0, 0.0), f(400.0, 0.0, 300.0), f(-400.0, 0.0, 300.0)],
            // The ceiling is not drawn.
            [f(-400.0, -400.0, 300.0), f(400.0, -400.0, 300.0), f(400.0, 400.0, 300.0)],
        ];
        let area = Area { centre: Vec2::ZERO, half: 512.0, feet: 0.0, inside: true };
        let p = picture(&[Arc::new(Mesh::from_triangles(tris))], &[], area);
        let at = |x: usize, y: usize| p[(y * SIDE + x) * 4 + 3];
        assert_eq!(at(10, 10), 0, "nothing there");
        assert!((40..120).contains(&at(200, 150)), "floor {}", at(200, 150));
        assert!(at(200, 255).max(at(200, 256)) == 255, "the wall");
    }
}
