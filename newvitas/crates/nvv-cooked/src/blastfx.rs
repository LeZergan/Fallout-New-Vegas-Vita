//! CPU-ready sprite emitters for explosions, sampled on the PC from the local NIFs.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FILE: &str = "combat/explosion_fx.json.gz";
pub const TEXTURES: &str = "combat/explosion_tex";
pub const SAMPLE_HZ: f32 = 60.0;
pub const MAX_EMISSION_SECONDS: f32 = 12.0;
/// The particle systems of placed objects: fires, smoke, steam, dust.
pub const PLACED_FILE: &str = "fx/placed.json.gz";

/// What [`PLACED_FILE`] holds.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PlacedCatalog {
    /// Their emitters, whose frames go round.
    pub models: Vec<Vec<Emitter>>,
    pub places: Vec<PlacedSystems>,
    /// The glow cards of placed objects' models: flat shapes that face the camera (lamps,
    /// sconces, torches), each model's.
    #[serde(default)]
    pub cards: Vec<Vec<Card>>,
    /// Where they stand (`model`: an index into `cards`).
    #[serde(default)]
    pub card_places: Vec<PlacedSystems>,
}

/// A flat shape facing the camera, in its model's space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub at: [f32; 3],
    /// Width and height.
    pub size: [f32; 2],
    pub uv: [f32; 4],
    /// Its file in [`TEXTURES`].
    pub texture: String,
    pub blend: [u8; 2],
    pub color: [f32; 4],
    pub lit: bool,
}

/// One reference with particle systems.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlacedSystems {
    pub form: u32,
    /// Its worldspace, or its interior cell.
    pub place: u32,
    pub interior: bool,
    pub at: [f32; 3],
    /// Its axes as they lie in the world.
    pub axis: [[f32; 3]; 3],
    pub scale: f32,
    pub model: usize,
    /// Disabled at the start (header flag 0x800).
    #[serde(default)]
    pub off: bool,
    /// Its enable parent, and whether it is the opposite of it.
    #[serde(default)]
    pub follows: Option<(u32, bool)>,
}

impl PlacedSystems {
    /// Whether it is in the world. `enabled`: what the game says of a reference; None for one
    /// it does not hold (most set dressing is left out of `game.snap`).
    pub fn shown(&self, enabled: impl Fn(u32) -> Option<bool>) -> bool {
        enabled(self.form)
            .or_else(|| self.follows.and_then(|(parent, opposite)| enabled(parent).map(|on| on != opposite)))
            .unwrap_or(!self.off)
    }
}

impl PlacedCatalog {
    pub fn read(file: impl std::io::Read) -> serde_json::Result<Self> {
        serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))
    }

    pub fn write(&self, file: impl std::io::Write) -> std::io::Result<()> {
        let mut compressed = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        serde_json::to_writer(&mut compressed, self)?;
        compressed.finish()?;
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    /// A present entry with no model is an authored invisible effect.
    pub explosions: BTreeMap<u32, Option<usize>>,
    pub models: Vec<Vec<Emitter>>,
}

impl Catalog {
    pub fn read(file: impl std::io::Read) -> serde_json::Result<Self> {
        serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))
    }

    pub fn write(&self, file: impl std::io::Write) -> std::io::Result<()> {
        let mut compressed = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        serde_json::to_writer(&mut compressed, self)?;
        compressed.finish()?;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub rate: f32,
    pub offset: [f32; 3],
    pub axis: [[f32; 3]; 3],
    pub speed: f32,
    pub radius: f32,
    pub life: f32,
    pub declination: f32,
    pub planar_angle: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Emitter {
    pub texture: String,
    /// NiAlphaProperty's source and destination factors, in NIF enum order.
    pub blend: [u8; 2],
    pub max: u16,
    /// 0 point, 1 box, 2 sphere, 3 cylinder, 4 sampled mesh vertices.
    pub shape: u8,
    pub volume: [f32; 3],
    pub points: Vec<[f32; 3]>,
    /// Speed, radius, life, declination and planar-angle spread.
    pub variation: [f32; 5],
    /// Angle, angle range, angular velocity and velocity range.
    pub spin: [f32; 4],
    pub spin_random_sign: bool,
    pub gravity: [f32; 3],
    pub drag: f32,
    /// Seconds to grow and shrink, followed by the scale at full size.
    pub grow_fade: [f32; 3],
    pub color: Vec<[f32; 4]>,
    /// Frame rectangles in (u0, v0, u1, v1) texture coordinates.
    pub uv: Vec<[f32; 4]>,
    pub frames: Vec<Frame>,
    /// Takes the light of where it is (a BSShaderPPLightingProperty: dust), else shows as it
    /// is (fire).
    #[serde(default)]
    pub lit: bool,
}

#[cfg(test)]
mod placed_tests {
    use super::PlacedSystems;

    #[test]
    fn what_the_game_does_not_hold_follows_its_parent_else_its_own_start() {
        let mut p = PlacedSystems { form: 1, place: 0, interior: false, at: [0.0; 3], axis: [[0.0; 3]; 3], scale: 1.0, model: 0, off: false, follows: None };
        assert!(p.shown(|_| None) && !p.shown(|_| Some(false)));
        p.off = true;
        assert!(!p.shown(|_| None));
        p.follows = Some((2, true));
        assert!(p.shown(|r| (r == 2).then_some(false)) && !p.shown(|r| (r == 2).then_some(true)));
    }
}
