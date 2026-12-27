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
    parse(nvv_cooked::files::lines(cooked.join("interiors").join("lights.txt")).unwrap_or_default().lines())
}

fn parse(lines: nvv_cooked::table::Lines) -> HashMap<u32, Vec<Lamp>> {
    let mut out: HashMap<u32, Vec<Lamp>> = HashMap::new();
    for l in lines {
        let Some(cell) = l.hex(0) else { continue };
        let f: Vec<f32> = (1..l.len()).filter_map(|k| l.f32(k)).collect();
        if f.len() < 5 || f[3] <= 0.0 {
            continue;
        }
        let colour = if f.len() >= 8 { Vec3::new(f[5], f[6], f[7]) } else { Vec3::splat(f[4]) };
        out.entry(cell).or_default().push(Lamp { at: Vec3::new(f[0], f[1], f[2]), radius: f[3], colour });
    }
    out
}

/// A lamp outdoors: whose reference it is, whether that starts disabled, and the region it
/// shines like ([`nvv_cooked::emittance`], 0: none, always the same).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outdoor {
    pub lamp: Lamp,
    pub reference: u32,
    pub disabled: bool,
    pub like: u16,
}

impl Outdoor {
    /// It as it shines now: a lamp that names a region has the colour of that region's
    /// weather on it, so the street and porch lamps are out by day. None for one that is out.
    pub fn now(&self, emittance: &nvv_cooked::emittance::Emittance) -> Option<Lamp> {
        let colour = emittance.color(self.like).map_or(self.lamp.colour, |c| self.lamp.colour * Vec3::from(c));
        (colour.max_element() > 0.01).then_some(Lamp { colour, ..self.lamp })
    }
}

/// The worldspaces' lamps, from the cook's `world/lights.txt`
/// (`<world> <x> <y> <z> <radius> <r> <g> <b> <reference> <starts disabled> <region>`); a
/// cook from before the regions gives lamps that always shine.
pub fn read_outdoor(lines: nvv_cooked::table::Lines) -> HashMap<u32, Vec<Outdoor>> {
    let mut out: HashMap<u32, Vec<Outdoor>> = HashMap::new();
    for l in lines {
        let (id, num) = (|i: usize| l.hex(i), |i: usize| l.f32(i));
        let at = |i: usize| Some(Vec3::new(num(i)?, num(i + 1)?, num(i + 2)?));
        if let (Some(world), Some(place), Some(radius), Some(colour), Some(reference)) = (id(0), at(1), num(4).filter(|r| *r > 0.0), at(5), id(8)) {
            out.entry(world).or_default().push(Outdoor { lamp: Lamp { at: place, radius, colour }, reference, disabled: l.is(9, "1"), like: num(10).map_or(0, |v| v as u16) });
        }
    }
    out
}

/// No lamp of the list.
pub const NONE: u8 = u8::MAX;
/// How many lamps outdoors light the world at once, the nearest [design].
pub const MOST_OUTDOORS: usize = 16;

/// Over how far a lamp dims before it is out of the lit ones ([design]).
const DIMS_OVER: f32 = 1200.0;

/// The lamps outdoors that light the world now, of all with how far the eye is from what
/// each reaches: the nearest [`MOST_OUTDOORS`], none beyond `far`. One about to be left out
/// has dimmed to nothing by then: the pieces of wall and road under it flashed on and off
/// as the player walked, 4,400 units ahead on the Strip.
pub fn nearest(mut all: Vec<(f32, Lamp)>, far: f32) -> Vec<Lamp> {
    all.retain(|(d, _)| *d < far);
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let edge = all.get(MOST_OUTDOORS).map_or(far, |l| l.0);
    all.truncate(MOST_OUTDOORS);
    all.into_iter().map(|(d, l)| Lamp { colour: l.colour * ((edge - d) / DIMS_OVER).clamp(0.0, 1.0), ..l }).collect()
}

/// Which of `lamps` (a bit each) reach the sphere `at`, `size`.
pub(crate) fn reaching(lamps: &[Lamp], at: Vec3, size: f32) -> u32 {
    lamps.iter().take(MOST_OUTDOORS).enumerate().filter(|(_, l)| l.at.distance_squared(at) < (l.radius + size).powi(2)).fold(0, |m, (i, _)| m | 1 << i)
}

/// The one of `lamps` in `mask` that lights the sphere `at`, `size` most ([`NONE`]: none
/// reaches it). One draw has one point light, so where two lamps' pools meet the piece
/// takes the one that is nearer to its middle for its strength.
pub(crate) fn strongest(lamps: &[Lamp], mask: u32, at: Vec3, size: f32) -> u8 {
    let mut best = (0.0f32, NONE);
    let mut left = mask;
    while left != 0 {
        let i = left.trailing_zeros() as usize;
        left &= left - 1;
        let l = &lamps[i];
        let d = l.at.distance(at);
        if d < l.radius + size {
            let power = l.colour.max_element() * l.reach((d - size).max(0.0)) * l.radius / (l.radius + d);
            if power > best.0 {
                best = (power, i as u8);
            }
        }
    }
    best.1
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
        let m = parse(nvv_cooked::table::lines("000F3DD3 196 44 48 87 0.900 0.9 0.5 0.1\n000F3DD3 1 2 3 24 0.5\nnonsense\n00000001 1 2 3 0 0.5\n"));
        assert_eq!(m.len(), 1);
        let l = &m[&0xF3DD3];
        assert_eq!((l[0].at, l[0].radius, l[0].colour), (Vec3::new(196.0, 44.0, 48.0), 87.0, Vec3::new(0.9, 0.5, 0.1)));
        assert_eq!(l[1].colour, Vec3::splat(0.5));
    }

    #[test]
    fn the_outdoor_lamps_read_and_the_nearest_lights_a_piece() {
        let m = read_outdoor(nvv_cooked::table::lines("000DA726 100 200 300 512 0.9 0.8 0.7 0010ABCD 1\n000DA726 1 2 3 0 1 1 1 00000001 0\nnonsense\n"));
        assert_eq!(m[&0xDA726], [Outdoor { lamp: Lamp { at: Vec3::new(100.0, 200.0, 300.0), radius: 512.0, colour: Vec3::new(0.9, 0.8, 0.7) }, reference: 0x10ABCD, disabled: true, like: 0 }]);
        let two = [lamp(0.0, 1.0), lamp(300.0, 1.0)];
        assert_eq!(reaching(&two, Vec3::new(120.0, 0.0, 0.0), 30.0), 1);
        let of = |x: f32, size: f32| strongest(&two, 3, Vec3::new(x, 0.0, 0.0), size);
        assert_eq!((of(40.0, 10.0), of(280.0, 10.0), of(150.0, 10.0)), (0, 1, NONE));
        assert_eq!((of(140.0, 100.0), of(160.0, 100.0)), (0, 1), "between them: the nearer one");
    }

    #[test]
    fn a_lamp_that_names_a_region_is_out_while_that_is_dark() {
        use nvv_cooked::emittance::{Emittance, Source};
        use nvv_cooked::sky::{SkyData, SkyWeather, COLOR_TYPES, DAY, SUNLIGHT, TIMES};
        // Like InvertedDaylightWeather: black sunlight by day, white at night.
        let mut colors = [[[0u8; 3]; TIMES]; COLOR_TYPES];
        colors[SUNLIGHT] = [[255; 3]; TIMES];
        colors[SUNLIGHT][DAY] = [0; 3];
        let dark = SkyWeather { name: String::new(), id: 7, transition: 0.0, night_only: false, colors, six_times: false, cloud_textures: Default::default(), cloud_colors: Default::default(), grades: Default::default(), fog: [0.0; 4], fog_power: [0.0; 2], cloud_speeds: [0; 4], glare: 0 };
        let sky = SkyData { sunrise: (6.0, 7.0), sunset: (18.0, 19.0), weathers: vec![dark], ..Default::default() };
        let mut e = Emittance::new(vec![Source::Region(vec![7])]);
        let m = read_outdoor(nvv_cooked::table::lines("000DA726 1 2 3 512 1.5 0.5 0.25 00000001 0 1\n000DA726 1 2 3 512 1.5 0.5 0.25 00000002 0 0\n000DA726 1 2 3 512 1.5 0.5 0.25 00000003 0\n"));
        let now = |e: &Emittance| -> Vec<Option<Vec3>> { m[&0xDA726].iter().map(|o| o.now(e).map(|l| l.colour)).collect() };
        let own = Some(Vec3::new(1.5, 0.5, 0.25));
        e.update(&sky, 12.0, None, None);
        assert_eq!(now(&e), [None, own, own], "by day");
        e.update(&sky, 1.0, None, None);
        assert_eq!(now(&e), [own; 3], "at night");
    }

    #[test]
    fn a_lamp_dims_before_it_is_left_out() {
        // A street of lamps 300 apart, walked along: no lamp's light jumps between two looks.
        let seen = |eye: f32| -> HashMap<i32, f32> {
            let all = (-40..40).map(|i| ((i as f32 * 300.0 - eye).abs() - 100.0, lamp(i as f32 * 300.0, 1.0))).collect();
            let lit = nearest(all, 9000.0);
            assert!(lit.len() <= MOST_OUTDOORS);
            lit.into_iter().map(|l| (l.at.x as i32, l.colour.x)).collect()
        };
        let mut was = seen(0.0);
        assert_eq!(was[&0], 1.0, "the near ones shine in full");
        for step in 1..200 {
            let now = seen(step as f32 * 10.0);
            for x in was.keys().chain(now.keys()) {
                let (a, b) = (was.get(x).copied().unwrap_or(0.0), now.get(x).copied().unwrap_or(0.0));
                assert!((a - b).abs() < 0.02, "lamp {x}: {a} to {b}");
            }
            was = now;
        }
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
