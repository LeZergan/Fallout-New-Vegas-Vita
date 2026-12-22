// SPDX-License-Identifier: GPL-3.0-or-later
//! The invisible walls the designers placed (`world/walls.txt`, `nvv-actors --loot`): boxes
//! that stop the player and nothing else [NVForever fnv-phys primitive.rs, layers.rs: the
//! Invisible Wall layer stops characters, shots and looks pass it].

use crate::loose::placement;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use std::collections::HashMap;

/// Walls are filed by squares this big, each under every square its box may touch.
const SQUARE: f32 = 2048.0;
/// How far from the player a wall counts: more than a step and the body's own size.
const NEAR: f32 = 300.0;

#[derive(Clone, Copy, Debug)]
pub struct Wall {
    pub reference: u32,
    /// The box: its middle and half sizes along its own axes.
    pub centre: Vec3,
    pub axes: [Vec3; 3],
    pub disabled: bool,
}

impl Wall {
    /// Whether `p` is inside the box made larger by `by`.
    fn holds(&self, p: Vec3, by: f32) -> bool {
        self.axes.iter().all(|a| {
            let half = a.length().max(0.01);
            ((p - self.centre).dot(*a) / half).abs() <= half + by
        })
    }
}

#[derive(Default)]
pub struct Walls {
    walls: Vec<Wall>,
    squares: HashMap<(Place, i32, i32), Vec<u32>>,
}

fn square(x: f32, y: f32) -> (i32, i32) {
    ((x / SQUARE).floor() as i32, (y / SQUARE).floor() as i32)
}

impl Walls {
    pub fn read(text: &str) -> Walls {
        let mut out = Walls::default();
        for l in text.lines() {
            let f: Vec<&str> = l.split(' ').collect();
            let place = match f.get(1).and_then(|p| p.split_at_checked(1)) {
                Some(("W", id)) => u32::from_str_radix(id, 16).ok().map(Place::Exterior),
                Some(("I", id)) => u32::from_str_radix(id, 16).ok().map(Place::Interior),
                _ => None,
            };
            let n: Vec<f32> = f.iter().skip(2).filter_map(|v| v.parse().ok()).collect();
            let (Some(place), Some(reference), true) = (place, f.first().and_then(|r| u32::from_str_radix(r, 16).ok()), n.len() >= 10) else { continue };
            let m: Mat4 = placement([n[0], n[1], n[2]], [n[3], n[4], n[5]], 1.0);
            let axes = [m.x_axis.truncate() * n[6], m.y_axis.truncate() * n[7], m.z_axis.truncate() * n[8]];
            let centre = Vec3::new(n[0], n[1], n[2]);
            let reach = axes.iter().fold(Vec3::ZERO, |r, a| r + a.abs()) + Vec3::splat(NEAR);
            let ((x0, y0), (x1, y1)) = (square(centre.x - reach.x, centre.y - reach.y), square(centre.x + reach.x, centre.y + reach.y));
            let k = out.walls.len() as u32;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    out.squares.entry((place, x, y)).or_default().push(k);
                }
            }
            out.walls.push(Wall { reference, centre, axes, disabled: n[9] != 0.0 });
        }
        out
    }

    pub fn len(&self) -> usize {
        self.walls.len()
    }

    pub fn is_empty(&self) -> bool {
        self.walls.is_empty()
    }

    /// The walls within reach of a body whose middle is `at`. One it already stands in does
    /// not hold it there (a script's move, an old save): only its outside is a wall.
    pub fn near(&self, place: Place, at: Vec3) -> impl Iterator<Item = &Wall> {
        let (x, y) = square(at.x, at.y);
        self.squares.get(&(place, x, y)).into_iter().flatten().map(|&k| &self.walls[k as usize]).filter(move |w| w.holds(at, NEAR) && !w.holds(at, 0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_counts_near_it_and_not_from_inside() {
        let w = Walls::read("00174E37 W000DA726 1000 0 0 0 0 1.5708 500 10 200 0\n00000002 I00000001 0 0 0 0 0 0 5 5 5 1\nbad line\n");
        assert_eq!(w.len(), 2);
        let near = |x: f32, y: f32| w.near(Place::Exterior(0xDA726), Vec3::new(x, y, 50.0)).map(|w| w.reference).collect::<Vec<u32>>();
        // Turned a quarter: long along y, thin along x.
        assert_eq!(near(900.0, 400.0), [0x174E37]);
        assert_eq!(near(900.0, 900.0), [0u32; 0], "past its end");
        assert_eq!(near(600.0, 0.0), [0u32; 0], "too far");
        assert_eq!(near(1005.0, 0.0), [0u32; 0], "inside it");
        assert_eq!(w.near(Place::Exterior(1), Vec3::new(900.0, 0.0, 0.0)).count(), 0);
        assert!(w.near(Place::Interior(1), Vec3::new(20.0, 0.0, 0.0)).next().unwrap().disabled);
    }
}
