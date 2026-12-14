// SPDX-License-Identifier: GPL-3.0-or-later
//! The rooms' lamps on what moves in them. A room's own geometry has its lamps baked into
//! its vertices; the people, the loose objects and the player's hands are lit here, each by
//! the lamps that reach it: the strongest as the shader's point light, the rest as ambient.

use crate::Lighting;
use glam::Vec3;
use std::collections::HashMap;
use std::path::Path;

/// What a surface gets on average, over every way it can face, of a light on one side.
const ALL_ROUND: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    pub at: Vec3,
    pub radius: f32,
    pub colour: Vec3,
}

impl Lamp {
    /// What reaches a point `d` away, of 1: the attenuation the rooms' bake uses.
    fn reach(&self, d: f32) -> f32 {
        (1.0 - (d / self.radius).powi(2)).max(0.0)
    }
}

/// The interiors' lamps by cell, from the cook's `interiors/lights.txt`
/// (`<cell> <x> <y> <z> <radius> <brightest channel> <r> <g> <b>`); a cook from before the
/// colours gives white ones.
pub fn read(cooked: &Path) -> HashMap<u32, Vec<Lamp>> {
    parse(&std::fs::read_to_string(cooked.join("interiors").join("lights.txt")).unwrap_or_default())
}

fn parse(text: &str) -> HashMap<u32, Vec<Lamp>> {
    let mut out: HashMap<u32, Vec<Lamp>> = HashMap::new();
    for l in text.lines() {
        let mut words = l.split(' ');
        let Some(cell) = words.next().and_then(|c| u32::from_str_radix(c, 16).ok()) else { continue };
        let f: Vec<f32> = words.filter_map(|v| v.parse().ok()).collect();
        if f.len() < 5 || f[3] <= 0.0 {
            continue;
        }
        let colour = if f.len() >= 8 { Vec3::new(f[5], f[6], f[7]) } else { Vec3::splat(f[4]) };
        out.entry(cell).or_default().push(Lamp { at: Vec3::new(f[0], f[1], f[2]), radius: f[3], colour });
    }
    out
}

/// `light` with the lamps that reach `at`. The strongest comes from its side by as much as
/// it is stronger than the next one, so that walking from one lamp to another never jumps.
/// A point light already on (the Pip-Boy's, a blast's) keeps its place.
pub fn lit(light: &Lighting, lamps: &[Lamp], at: Vec3) -> Lighting {
    let mut out = *light;
    let mut first: Option<(&Lamp, f32, f32)> = None;
    let mut second = 0.0f32;
    for l in lamps {
        let d2 = l.at.distance_squared(at);
        if d2 >= l.radius * l.radius {
            continue;
        }
        let d = d2.sqrt();
        let k = l.reach(d);
        out.ambient += l.colour * (k * ALL_ROUND);
        let power = k * l.colour.max_element();
        match first {
            Some((.., p)) if power <= p => second = second.max(power),
            _ => {
                second = first.map_or(0.0, |f| f.2);
                first = Some((l, d, power));
            }
        }
    }
    if let (Some((l, d, power)), true) = (first, light.point[3] < 1.0) {
        let lead = 1.0 - second / power.max(1e-6);
        out.ambient -= l.colour * (l.reach(d) * ALL_ROUND * lead);
        out.point = [l.at.x, l.at.y, l.at.z, l.radius];
        // The shader's point light falls off as 1 - d/r: at `at` this gives 1 - (d/r)^2.
        out.point_col = l.colour * ((1.0 + d / l.radius) * lead);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(x: f32, c: f32) -> Lamp {
        Lamp { at: Vec3::new(x, 0.0, 0.0), radius: 100.0, colour: Vec3::splat(c) }
    }

    #[test]
    fn both_lamp_files_read() {
        let m = parse("000F3DD3 196 44 48 87 0.900 0.9 0.5 0.1\n000F3DD3 1 2 3 24 0.5\nnonsense\n00000001 1 2 3 0 0.5\n");
        assert_eq!(m.len(), 1);
        let l = &m[&0xF3DD3];
        assert_eq!((l[0].at, l[0].radius, l[0].colour), (Vec3::new(196.0, 44.0, 48.0), 87.0, Vec3::new(0.9, 0.5, 0.1)));
        assert_eq!(l[1].colour, Vec3::splat(0.5));
    }

    #[test]
    fn out_of_reach_changes_nothing() {
        let base = Lighting::default();
        let l = lit(&base, &[lamp(0.0, 1.0)], Vec3::new(100.0, 0.0, 0.0));
        assert_eq!((l.ambient, l.point, l.point_col), (base.ambient, base.point, base.point_col));
    }

    #[test]
    fn one_lamp_shines_from_its_side_with_the_bakes_falloff() {
        let base = Lighting::default();
        let l = lit(&base, &[lamp(0.0, 0.8)], Vec3::new(50.0, 0.0, 0.0));
        assert!((l.ambient - base.ambient).length() < 1e-6);
        assert_eq!(l.point, [0.0, 0.0, 0.0, 100.0]);
        // Through the shader's 1 - d/r: 0.8 (1 - 0.25).
        assert!((l.point_col.x * 0.5 - 0.8 * 0.75).abs() < 1e-6);
    }

    #[test]
    fn walking_past_the_middle_of_two_lamps_does_not_jump() {
        let at = |x: f32| lit(&Lighting::default(), &[lamp(0.0, 1.0), lamp(80.0, 1.0)], Vec3::new(x, 0.0, 0.0));
        let (a, b) = (at(39.99), at(40.01));
        assert!((a.ambient - b.ambient).length() < 1e-2);
        assert!(a.point_col.length() < 1e-2 && b.point_col.length() < 1e-2);
        assert_ne!(a.point, b.point);
    }

    #[test]
    fn a_light_already_on_stays() {
        let on = Lighting { point: [1.0, 2.0, 3.0, 50.0], point_col: Vec3::ONE, ..Lighting::default() };
        let l = lit(&on, &[lamp(0.0, 1.0)], Vec3::ZERO);
        assert_eq!((l.point, l.point_col), (on.point, on.point_col));
        assert!((l.ambient.x - on.ambient.x - ALL_ROUND).abs() < 1e-6);
    }
}
