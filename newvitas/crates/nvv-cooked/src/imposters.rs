// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What stands in for a place seen from far off (`imposters.txt`): flat copies of buildings, walls
//! and overpasses, and the glows of the Strip. The original draws a reference with the "Imposter"
//! flag while the player is in a region whose list names it, at any distance, and never with its
//! cell [NVForever `fnv_world::imposter`, spec-notes/world.md section 2; documented: GECK wiki
//! "Reference"]. Drawn with the cells, they stood in the very buildings they stand in for: the
//! overpass at Freeside stayed coarse however near one came (the user's report, 2026-12-26).
//!
//! The cook bakes those that the same regions show, and that stand together, into one file, named
//! and laid out as an interior's (`interiors/<FormID>.nvc`, the FormID of the first of them).
//! Those scripts light and put out, or the game shows and hides (the Strip's neon), stay objects of
//! their own (`crate::objects`) and are named by their reference, after a `+`.
//! A line per area of a region: `<world hex> <file hex>,+<reference hex>... <x> <y> <x> <y>...`.

use std::io;
use std::path::Path;

pub const FILE: &str = "imposters.txt";
/// The side of a square whose imposters share a file: positions reach 16,384 units from a
/// file's middle, which leaves half as much for what stands over its edge.
pub const SQUARE: f32 = 16384.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub world: u32,
    /// What it shows: files.
    pub shows: Vec<u32>,
    /// And the objects drawn on their own.
    pub own: Vec<u32>,
    pub corners: Vec<[f32; 2]>,
}

impl Area {
    /// Whether a place lies in it (even-odd rule, as `fnv_world::imposter::inside`).
    pub fn holds(&self, x: f32, y: f32) -> bool {
        let n = self.corners.len();
        (0..n).fold(false, |inside, i| {
            let ([xi, yi], [xj, yj]) = (self.corners[i], self.corners[(i + n - 1) % n]);
            inside != ((yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi)
        })
    }
}

pub fn write(areas: &[Area]) -> String {
    let mut t = String::new();
    for a in areas {
        let files: Vec<String> = a.shows.iter().map(|f| format!("{f:08X}")).chain(a.own.iter().map(|r| format!("+{r:08X}"))).collect();
        let corners: Vec<String> = a.corners.iter().map(|c| format!("{} {}", c[0], c[1])).collect();
        t += &format!("{:08X} {} {}\n", a.world, files.join(","), corners.join(" "));
    }
    t
}

pub fn read(text: &str) -> io::Result<Vec<Area>> {
    let line = |l: &str| -> Option<Area> {
        let mut f = l.split_whitespace();
        let world = u32::from_str_radix(f.next()?, 16).ok()?;
        let (mut shows, mut own) = (Vec::new(), Vec::new());
        for h in f.next()?.split(',') {
            let (list, h) = h.strip_prefix('+').map_or((&mut shows, h), |r| (&mut own, r));
            list.push(u32::from_str_radix(h, 16).ok()?);
        }
        let at = f.map(|v| v.parse().ok()).collect::<Option<Vec<f32>>>()?;
        (at.len() >= 6 && at.len() % 2 == 0).then(|| Area { world, shows, own, corners: at.chunks_exact(2).map(|c| [c[0], c[1]]).collect() })
    };
    text.lines().filter(|l| !l.trim().is_empty()).map(|l| line(l).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{FILE}: {l}")))).collect()
}

/// The areas of worldspace `world` (none from a cook that has none).
pub fn load(cooked: &Path, world: u32) -> Vec<Area> {
    load_all(cooked).into_iter().filter(|a| a.world == world).collect()
}

pub fn load_all(cooked: &Path) -> Vec<Area> {
    crate::files::read_to_string(cooked.join(FILE)).ok().and_then(|t| read(&t).ok()).unwrap_or_default()
}

/// The files shown to someone standing at (x, y), each once, in order.
pub fn shown(areas: &[Area], x: f32, y: f32) -> Vec<u32> {
    let mut files: Vec<u32> = areas.iter().filter(|a| a.holds(x, y)).flat_map(|a| a.shows.iter().copied()).collect();
    files.sort_unstable();
    files.dedup();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_shows_its_own_from_inside_it_only() {
        let square = |x: f32| vec![[x, 0.0], [x + 10.0, 0.0], [x + 10.0, 10.0], [x, 10.0]];
        let areas = vec![
            Area { world: 7, shows: vec![0x12, 0x10], own: vec![0x20], corners: square(0.0) },
            Area { world: 7, shows: vec![0x12], own: vec![], corners: square(5.0) },
            Area { world: 8, shows: vec![], own: vec![0x13, 0x14], corners: vec![[0.5, -3.25], [9.0, 0.0], [4.0, 8.0]] },
        ];
        let again = read(&write(&areas)).unwrap();
        assert_eq!(again, areas);
        assert_eq!(shown(&again[..2], 7.0, 5.0), [0x10, 0x12]);
        assert_eq!(shown(&again[..2], 12.0, 5.0), [0x12]);
        assert!(shown(&again[..2], 20.0, 5.0).is_empty());
        assert!(read("000DA726 12 1 2 3").is_err());
    }
}
