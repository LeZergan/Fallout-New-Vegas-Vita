//! The marks shots and blasts leave on walls, floors and the land (`actors/marks.txt`, written by
//! nvv-actors marks.rs): bullet holes, burns, scorched ground. As the original keeps them
//! [NVForever docs/spec-notes/impact-decals.md §3, observed]: up to `uMaxDecals` (100) stay for
//! good; past that the oldest fade away `fDecalLifetime` (10 s) later. They are not saved.

use glam::Vec3;
use nvv_cooked::interiors::Place;
use std::collections::{HashMap, VecDeque};

/// `uMaxDecals:Decals`.
pub const MAX: usize = 100;
/// The most at once, the fading ones among them.
pub const CEILING: usize = 132;
/// `fDecalLifetime:Display`, and the last of it over which a mark fades.
pub const LIFETIME: f32 = 10.0;
pub const FADE: f32 = 1.0;
/// Marks farther than this are not drawn (the quality settings' `fDecalLOD2` 1000, half as far
/// again for the big ones) [design].
pub const SHOWN: f32 = 1500.0;
/// A mark wider than this is laid over the ground in pieces.
const PIECE: f32 = 64.0;

/// One material's mark.
#[derive(Clone, Debug, PartialEq)]
pub struct Kind {
    pub texture: String,
    pub least: f32,
    pub most: f32,
    pub depth: f32,
    pub color: [f32; 3],
}

#[derive(Clone, Debug, Default)]
pub struct Marks {
    weapons: HashMap<u32, u32>,
    explosions: HashMap<u32, u32>,
    kinds: HashMap<u32, HashMap<String, Kind>>,
}

/// What struck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Weapon(u32),
    Explosion(u32),
}

impl Marks {
    pub fn parse(text: &str) -> Marks {
        let mut m = Marks::default();
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            match f[..] {
                [who @ ("weapon" | "explosion"), id, set] => {
                    if let (Some(id), Some(set)) = (hex(id), hex(set)) {
                        if who == "weapon" { &mut m.weapons } else { &mut m.explosions }.insert(id, set);
                    }
                }
                ["mark", set, material, texture, least, most, depth, r, g, b] => {
                    let n = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite());
                    if let (Some(set), Some(least), Some(most), Some(depth), Some(r), Some(g), Some(b)) = (hex(set), n(least), n(most), n(depth), n(r), n(g), n(b)) {
                        let kind = Kind { texture: texture.to_string(), least, most, depth: depth.max(4.0), color: [r / 255.0, g / 255.0, b / 255.0] };
                        m.kinds.entry(set).or_default().insert(material.to_string(), kind);
                    }
                }
                _ => {}
            }
        }
        m
    }

    pub fn of(&self, by: By, material: &str) -> Option<&Kind> {
        let set = match by {
            By::Weapon(w) => self.weapons.get(&w),
            By::Explosion(x) => self.explosions.get(&x),
        }?;
        self.kinds.get(set)?.get(material)
    }
}

/// A piece of a mark: its corners and their places in the texture.
pub type Cell = ([Vec3; 4], [[f32; 2]; 4]);

/// One mark, laid.
#[derive(Clone, Debug)]
pub struct Mark {
    pub place: Place,
    pub at: Vec3,
    pub normal: Vec3,
    pub texture: usize,
    pub color: [f32; 3],
    pub cells: Vec<Cell>,
    /// Seconds left, once the marks are too many.
    pub left: Option<f32>,
}

impl Mark {
    pub fn alpha(&self) -> f32 {
        self.left.map_or(1.0, |l| (l / FADE).clamp(0.0, 1.0))
    }
}

/// Lays a mark `side` wide at `at` on the surface facing `normal`, turned by `spin`, the
/// texture's quarter `quarter` on it. `under(a, b)` is where the line from `a` to `b` first meets
/// a surface. Pieces with a corner off the surface (past an edge, deeper than `depth`) are left
/// out; a small mark is made smaller until it fits. Empty when none fits.
pub fn lay(at: Vec3, normal: Vec3, side: f32, spin: f32, depth: f32, quarter: u8, under: &mut dyn FnMut(Vec3, Vec3) -> Option<Vec3>) -> Vec<Cell> {
    let n = normal.normalize_or(Vec3::Z);
    let t0 = if n.z.abs() > 0.9 { Vec3::X } else { Vec3::Z.cross(n).normalize_or(Vec3::X) };
    let (s, c) = spin.sin_cos();
    let t = t0 * c + n.cross(t0) * s;
    let b = n.cross(t);
    let reach = depth.clamp(4.0, 64.0);
    let (u0, v0) = ((quarter % 2) as f32 * 0.5, (quarter / 2 % 2) as f32 * 0.5);
    let grid = ((side / PIECE).ceil() as usize).clamp(1, 5);
    let sizes: &[f32] = if grid == 1 { &[1.0, 0.6, 0.35] } else { &[1.0] };
    for k in sizes {
        let side = side * k;
        // The grid's corners on the surface.
        let mut points = [[None; 6]; 6];
        for (j, row) in points.iter_mut().enumerate().take(grid + 1) {
            for (i, p) in row.iter_mut().enumerate().take(grid + 1) {
                let (x, y) = (i as f32 / grid as f32 - 0.5, j as f32 / grid as f32 - 0.5);
                let from = at + (t * x + b * y) * side;
                *p = under(from + n * reach, from - n * reach);
            }
        }
        let mut cells = Vec::new();
        for j in 0..grid {
            for i in 0..grid {
                let corner = |i: usize, j: usize| Some((points[j][i]? + n * 0.4, [u0 + 0.5 * i as f32 / grid as f32, v0 + 0.5 * (1.0 - j as f32 / grid as f32)]));
                if let (Some(a), Some(b), Some(c), Some(d)) = (corner(i, j), corner(i + 1, j), corner(i + 1, j + 1), corner(i, j + 1)) {
                    cells.push(([a.0, b.0, c.0, d.0], [a.1, b.1, c.1, d.1]));
                }
            }
        }
        if !cells.is_empty() {
            return cells;
        }
    }
    Vec::new()
}

/// Adds `mark`; past [`MAX`] the oldest begins to fade, past [`CEILING`] it goes at once.
pub fn add(marks: &mut VecDeque<Mark>, mark: Mark) {
    marks.push_back(mark);
    while marks.len() > CEILING {
        marks.pop_front();
    }
    let staying = marks.iter().filter(|m| m.left.is_none()).count();
    if staying > MAX {
        for m in marks.iter_mut().filter(|m| m.left.is_none()).take(staying - MAX) {
            m.left = Some(LIFETIME);
        }
    }
}

/// The fading ones, `dt` on.
pub fn step(marks: &mut VecDeque<Mark>, dt: f32) {
    if marks.front().is_some_and(|m| m.left.is_some()) {
        for m in marks.iter_mut() {
            if let Some(l) = &mut m.left {
                *l -= dt;
            }
        }
        marks.retain(|m| m.left.is_none_or(|l| l > 0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_gives_a_weapons_mark() {
        let m = Marks::parse("weapon 0000434F 00000010\nexplosion 00000020 00000011\nmark 00000010 stone a.dds 10 28 16 255 128 0\n");
        let k = m.of(By::Weapon(0x434F), "stone").unwrap();
        assert_eq!((k.texture.as_str(), k.least, k.most, k.depth), ("a.dds", 10.0, 28.0, 16.0));
        assert!(m.of(By::Weapon(0x434F), "water").is_none() && m.of(By::Explosion(0x20), "stone").is_none());
    }

    /// The floor is z 0 where x < `edge`.
    fn floor(edge: f32) -> impl FnMut(Vec3, Vec3) -> Option<Vec3> {
        move |a, b| {
            let t = a.z / (a.z - b.z);
            let p = a + (b - a) * t;
            ((0.0..=1.0).contains(&t) && p.x < edge).then_some(p)
        }
    }

    #[test]
    fn marks_stay_on_their_surface() {
        let at = |x: f32| Vec3::new(x, 0.0, 0.0);
        let whole = lay(at(0.0), Vec3::Z, 20.0, 0.0, 16.0, 3, &mut floor(100.0));
        assert_eq!(whole.len(), 1);
        assert!(whole[0].0.iter().all(|p| (p.z - 0.4).abs() < 1e-4) && whole[0].1.iter().all(|u| u[0] >= 0.5 && u[1] >= 0.5));
        // At an edge it is made smaller, and past one there is none.
        let small = lay(at(0.0), Vec3::Z, 20.0, 0.0, 16.0, 0, &mut floor(5.0));
        assert!(small[0].0.iter().all(|p| p.x < 5.0));
        assert!(lay(at(0.0), Vec3::Z, 20.0, 0.0, 16.0, 0, &mut floor(1.0)).is_empty());
        // A scorch keeps the pieces that lie on the ground.
        assert_eq!(lay(at(0.0), Vec3::Z, 256.0, 0.0, 96.0, 0, &mut floor(1000.0)).len(), 16);
        assert_eq!(lay(at(0.0), Vec3::Z, 256.0, 0.0, 96.0, 0, &mut floor(1.0)).len(), 8);
    }

    #[test]
    fn the_oldest_fade_only_past_the_limit() {
        let mut m = VecDeque::new();
        let one = |k: usize| Mark { place: Place::Exterior(1), at: Vec3::X * k as f32, normal: Vec3::Z, texture: 0, color: [1.0; 3], cells: Vec::new(), left: None };
        for k in 0..MAX {
            add(&mut m, one(k));
        }
        step(&mut m, 1000.0);
        assert_eq!(m.len(), MAX);
        add(&mut m, one(MAX));
        step(&mut m, 5.0);
        assert_eq!(m.len(), MAX + 1);
        step(&mut m, 6.0);
        assert!(m.len() == MAX && m[0].at.x == 1.0);
        for k in 0..500 {
            add(&mut m, one(k));
        }
        assert_eq!(m.len(), CEILING);
    }
}
