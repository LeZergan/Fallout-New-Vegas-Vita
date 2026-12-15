//! The grenade indicator, as NVForever's engine/nvf-play/src/grenade_indicator.rs
//! (docs/spec-notes/hud.md §15): a mark on the HUD for each live grenade whose blast would
//! reach the player.
//!
//! - **The picture** (`template_explosive_indicator` of `menus\prefabs\HUDTemplates.xml`,
//!   placed under `Explosive_positioning_rect`): `explosive_indicator.dds` (cooked as
//!   `ui/hud/grenade.dds`) in the HUD's alternative colour, a box of 151 x 187 interface
//!   units whose top left is 75 left of and 93 above the mark's point, the picture at zoom
//!   120 cut to the box.
//! - **Which**: a live lobbed grenade with an explosion within its radius plus
//!   [`REACH_MARGIN`] of the player's feet, not the player's own in its first
//!   [`OWN_GRACE`] seconds; at most [`MOST_SHOWN`], the nearest first.
//! - **Where**: in view, on the grenade, upright; out of view or behind, on the view's edge
//!   [`EDGE_INSET`] in, the way it lies, its point turned toward it.

use crate::mainmenu::UNIT;
use nvv_render::ui::Ui;

pub const BOX: [f32; 2] = [151.0, 187.0];
pub const BOX_AT: [f32; 2] = [-75.0, -93.0];
pub const ZOOM: f32 = 120.0;
pub const REACH_MARGIN: f32 = 64.0;
pub const OWN_GRACE: f32 = 0.5;
/// Interface units in from the view's edge.
pub const EDGE_INSET: f32 = 90.0;
pub const MOST_SHOWN: usize = 8;
/// The picture's texels [observed: explosive_indicator.dds is 128 x 128].
const TEXELS: f32 = 128.0;

/// Whether a blast of `radius` at `at` reaches the player standing at `feet`.
pub fn reaches(at: [f32; 3], radius: f32, feet: [f32; 3]) -> bool {
    let d = [at[0] - feet[0], at[1] - feet[1], at[2] - feet[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= radius + REACH_MARGIN
}

/// Where a mark stands on the view (`size` pixels) and its turn (radians, clockwise): on
/// `on_screen` when that is inside the view, upright; else on the edge, `inset` pixels in,
/// the way `side` points from the view's middle (y down), its point toward it.
pub fn mark_place(on_screen: Option<[f32; 2]>, side: [f32; 2], size: [f32; 2], inset: f32) -> ([f32; 2], f32) {
    if let Some(p) = on_screen.filter(|p| p[0] >= 0.0 && p[1] >= 0.0 && p[0] <= size[0] && p[1] <= size[1]) {
        return (p, 0.0);
    }
    let mid = [size[0] / 2.0, size[1] / 2.0];
    let len = (side[0] * side[0] + side[1] * side[1]).sqrt();
    let dir = if len > 1e-4 { [side[0] / len, side[1] / len] } else { [0.0, 1.0] };
    let half = [(mid[0] - inset).max(1.0), (mid[1] - inset).max(1.0)];
    let reach = (half[0] / dir[0].abs().max(1e-6)).min(half[1] / dir[1].abs().max(1e-6));
    ([mid[0] + dir[0] * reach, mid[1] + dir[1] * reach], dir[0].atan2(-dir[1]))
}

/// Draws a mark at `at` (pixels) turned by `angle` about it, in `colour`.
pub fn draw(ui: &mut Ui, texture: usize, at: [f32; 2], angle: f32, colour: [f32; 4]) {
    let drawn = TEXELS * ZOOM / 100.0;
    let shown = [drawn.min(BOX[0]), drawn.min(BOX[1])];
    let uv = [0.0, 0.0, shown[0] / drawn, shown[1] / drawn];
    // The picture's middle from the point, turned with it.
    let off = [(BOX_AT[0] + shown[0] / 2.0) * UNIT, (BOX_AT[1] + shown[1] / 2.0) * UNIT];
    let (s, c) = angle.sin_cos();
    let centre = [at[0] + off[0] * c - off[1] * s, at[1] + off[0] * s + off[1] * c];
    ui.image_region_rotated_tinted(texture, centre, [shown[0] * UNIT, shown[1] * UNIT], angle, uv, colour);
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: [f32; 2] = [960.0, 544.0];

    #[test]
    fn in_view_it_stands_on_the_grenade_upright() {
        assert_eq!(mark_place(Some([500.0, 300.0]), [-1.0, -1.0], VIEW, 50.0), ([500.0, 300.0], 0.0));
    }

    #[test]
    fn out_of_view_it_sits_on_the_edge_pointing_at_it() {
        // Behind and to the right: on the right edge, turned a quarter clockwise.
        let (at, angle) = mark_place(None, [1.0, 0.0], VIEW, 50.0);
        assert_eq!(at, [910.0, 272.0]);
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        // Below: on the bottom edge, its point down.
        let (at, angle) = mark_place(Some([480.0, 900.0]), [0.0, 1.0], VIEW, 50.0);
        assert_eq!(at, [480.0, 494.0]);
        assert!((angle.abs() - std::f32::consts::PI).abs() < 1e-5);
    }

    #[test]
    fn only_a_blast_that_reaches() {
        assert!(reaches([300.0, 0.0, 0.0], 256.0, [0.0; 3]));
        assert!(!reaches([400.0, 0.0, 0.0], 256.0, [0.0; 3]));
    }
}
