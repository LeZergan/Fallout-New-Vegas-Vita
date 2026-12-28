//! Blood on the floor and the walls: a mark of the flesh decal (`textures\decals\
//! impactdecalflesh01.dds`, four marks in a 2 x 2 grid [NVForever impact-decals.md]) laid flat on
//! the surface where a body fell and where a limb was severed or burst. They are laid over the
//! ground and drawn as the marks of shots are: as flat models they sank into uneven ground,
//! and those over each other flashed (the user's play, 2026-12-28). At most
//! [`MAX`] stay, the oldest going first; the places the rules of the original leave unsaid
//! (how many, how big, how long) are the port's own [design].

use glam::Vec3;
use nvv_cooked::interiors::Place;

/// The most decals kept at once.
pub const MAX: usize = 24;

/// Decals farther from the player than this are not drawn.
pub const SHOWN: f32 = 4500.0;

/// What `World` is asked to cast: where, along which way (zero: only the floor), how many marks,
/// and how large.
#[derive(Clone, Copy, Debug)]
pub struct Cast {
    pub at: Vec3,
    pub dir: Vec3,
    pub marks: u32,
    pub size: f32,
}

/// One mark on a surface.
#[derive(Clone, Debug)]
pub struct Decal {
    pub place: Place,
    pub at: Vec3,
    pub normal: Vec3,
    /// Its pieces, as a shot's mark has them ([`crate::marks::lay`]).
    pub cells: Vec<crate::marks::Cell>,
}

/// How deep the ground may fall away under a mark.
pub const DEPTH: f32 = 24.0;

/// The normal of the land at (`x`, `y`), from its heights around.
pub fn land_normal(height: &dyn Fn(f32, f32) -> Option<f32>, x: f32, y: f32) -> Vec3 {
    const D: f32 = 24.0;
    let h = |dx: f32, dy: f32| height(x + dx, y + dy);
    match (h(D, 0.0), h(-D, 0.0), h(0.0, D), h(0.0, -D)) {
        (Some(a), Some(b), Some(c), Some(d)) => Vec3::new(-(a - b) / (2.0 * D), -(c - d) / (2.0 * D), 1.0).normalize_or(Vec3::Z),
        _ => Vec3::Z,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_land_normal_leans_away_from_the_rise() {
        let n = land_normal(&|x, _| Some(x * 0.5), 0.0, 0.0);
        assert!(n.x < 0.0 && n.z > 0.0 && (n.length() - 1.0).abs() < 1e-5);
    }
}
