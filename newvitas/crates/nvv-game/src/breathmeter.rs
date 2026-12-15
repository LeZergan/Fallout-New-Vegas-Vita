//! The HUD's breath meter (`BreathMeter` of `menus\main\hud_main_menu.xml`), as NVForever's
//! engine/nvf-play/src/hud_breath.rs draws it (docs/spec-notes/drowning.md §3): the model
//! `AirTimer01.NIF` (the word "O2" and sixteen ticks round it, cooked by `nvv-actors --air`
//! to `ui/hud/air_meter.txt` and `air_meter.dds`) in a box of 64 x 64 interface units in
//! the HUD's colour, centred across the view and high on it. Its sequence `Forward` switches
//! the ticks off one by one; the meter shows the sequence at the time of the breath used:
//! all lit with a whole breath, none with none. Up while the head is under water and until
//! the breath is whole again.

use crate::mainmenu::UNIT;
use nvv_render::ui::{Ui, AMBER};

/// The menu's box, interface units [NVForever hud_breath.rs BOX].
const BOX: f32 = 64.0;
/// The box's centre, interface units from the view's top [NVForever hud_breath.rs CENTRE_Y:
/// `breath_meter_menu.xml`'s bar 72 down and 64 high].
const CENTRE_Y: f32 = 72.0 + 32.0;

/// A flat piece of the model: a part of the texture turned on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub node: String,
    /// Centre and size, model units (x right, y up); angle radians anticlockwise.
    pub centre: [f32; 2],
    pub size: [f32; 2],
    pub angle: f32,
    pub uv: [f32; 4],
    /// The node's vis keys (time, shown); none: always shown.
    pub keys: Vec<(f32, bool)>,
}

impl Piece {
    /// Shown at the sequence's time `t`: the last key at or before it, else the first.
    pub fn lit(&self, t: f32) -> bool {
        self.keys.iter().rev().find(|(k, _)| *k <= t).or(self.keys.first()).is_none_or(|(_, v)| *v)
    }
}

/// The cooked model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AirModel {
    pub length: f32,
    pub pieces: Vec<Piece>,
    /// The pieces' bounds, model units: min x, min y, max x, max y.
    pub bounds: [f32; 4],
}

impl AirModel {
    /// Reads `air_meter.txt` (`nvv-actors` airmeter.rs); None when it says nothing usable.
    pub fn parse(text: &str) -> Option<AirModel> {
        let mut m = AirModel { bounds: [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY], ..AirModel::default() };
        for line in text.lines() {
            let mut w = line.split_whitespace();
            match w.next() {
                Some("length") => m.length = w.next()?.parse().ok()?,
                Some("piece") => {
                    let node = w.next()?.to_string();
                    let mut n = [0.0f32; 9];
                    for v in &mut n {
                        *v = w.next()?.parse().ok()?;
                    }
                    let keys = w.filter_map(|k| k.split_once(':')).filter_map(|(t, v)| Some((t.parse().ok()?, v == "1"))).collect();
                    let p = Piece { node, centre: [n[0], n[1]], size: [n[2], n[3]], angle: n[4], uv: [n[5], n[6], n[7], n[8]], keys };
                    // The turned square's own bounds.
                    let (s, c) = (p.angle.sin().abs(), p.angle.cos().abs());
                    let half = [(p.size[0] * c + p.size[1] * s) / 2.0, (p.size[0] * s + p.size[1] * c) / 2.0];
                    m.bounds = [m.bounds[0].min(p.centre[0] - half[0]), m.bounds[1].min(p.centre[1] - half[1]), m.bounds[2].max(p.centre[0] + half[0]), m.bounds[3].max(p.centre[1] + half[1])];
                    m.pieces.push(p);
                }
                _ => {}
            }
        }
        (!m.pieces.is_empty()).then_some(m)
    }

    /// The sequence's time for a share of breath left (1 whole, 0 none).
    pub fn time_at(&self, left: f32) -> f32 {
        (1.0 - left.clamp(0.0, 1.0)) * self.length
    }

    /// Draws it with `texture` for a share of breath `left`, at the HUD's `alpha`.
    pub fn draw(&self, ui: &mut Ui, texture: usize, left: f32, alpha: f32) {
        let [x0, y0, x1, y1] = self.bounds;
        let zoom = BOX / (x1 - x0).max(y1 - y0).max(1e-3) * UNIT;
        let (mid_x, mid_y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (cx, cy) = (480.0, CENTRE_Y * UNIT);
        let t = self.time_at(left);
        let col = [AMBER[0], AMBER[1], AMBER[2], alpha];
        for p in self.pieces.iter().filter(|p| p.lit(t)) {
            let at = [cx + (p.centre[0] - mid_x) * zoom, cy - (p.centre[1] - mid_y) * zoom];
            // The screen's y runs down: the model's anticlockwise turn is the other way here.
            ui.image_region_rotated_tinted(texture, at, [p.size[0] * zoom, p.size[1] * zoom], -p.angle, p.uv, col);
        }
    }
}

/// Whether the meter is up: the head under water, or the breath not yet whole
/// [NVForever hud_breath.rs `shown`].
pub fn shown(under: bool, left: f32) -> bool {
    under || left < 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "length 0.53333336\n\
        piece Tick16 0.2 25.9 12.6 19.9 0 0.08 0.08 0.29 0.41 0:1 0.5:1 0.53333336:0\n\
        piece Tick01 10.1 23.8 12.6 19.9 -0.39 0.08 0.08 0.29 0.41 0:1 0.033333335:0 0.53333336:0\n\
        piece O2_NonAccum 3.5 -1.8 32.3 35.2 0 0.38 0.06 0.85 0.57\n";

    #[test]
    fn the_model_reads_its_pieces_and_keys() {
        let m = AirModel::parse(TEXT).unwrap();
        assert_eq!(m.pieces.len(), 3);
        assert_eq!(m.pieces[2].node, "O2_NonAccum");
        assert!(m.pieces[2].keys.is_empty());
        assert!((m.length - 0.5333).abs() < 1e-3);
        assert!(m.bounds[3] > 25.9 && m.bounds[1] < -1.8);
        assert_eq!(AirModel::parse("length 1\n"), None);
    }

    #[test]
    fn the_ticks_go_out_one_by_one_as_breath_is_used() {
        let m = AirModel::parse(TEXT).unwrap();
        let lit = |left: f32| m.pieces.iter().map(|p| p.lit(m.time_at(left))).collect::<Vec<_>>();
        assert_eq!(lit(1.0), [true, true, true]);
        // Tick01 goes first, Tick16 last; the word always stays.
        assert_eq!(lit(0.9), [true, false, true]);
        assert_eq!(lit(0.0), [false, false, true]);
    }

    #[test]
    fn up_under_water_and_until_the_breath_is_whole() {
        assert!(shown(true, 1.0));
        assert!(shown(false, 0.5));
        assert!(!shown(false, 1.0));
    }
}
