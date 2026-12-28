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

/// Lets go of the room the lists were read into and did not need: up to as much again as they have, for good (2 MiB on the
/// Vita, 2026-12-28).
fn fit(models: &mut [Vec<Emitter>]) {
    for e in models.iter_mut().flatten() {
        e.points.shrink_to_fit();
        e.color.shrink_to_fit();
        e.uv.shrink_to_fit();
        e.frames.shrink_to_fit();
    }
}

impl PlacedCatalog {
    pub fn read(file: impl std::io::Read) -> serde_json::Result<Self> {
        let mut read: Self = serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))?;
        fit(&mut read.models);
        Ok(read)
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
    /// The light an explosion sets (EXPL DATA's LIGH): its radius, its colour by its fade; one
    /// without a light is left out. Empty in older cooks.
    #[serde(default)]
    pub lights: BTreeMap<u32, [f32; 4]>,
}

impl Catalog {
    pub fn read(file: impl std::io::Read) -> serde_json::Result<Self> {
        let mut read: Self = serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))?;
        fit(&mut read.models);
        Ok(read)
    }

    pub fn write(&self, file: impl std::io::Write) -> std::io::Result<()> {
        let mut compressed = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        serde_json::to_writer(&mut compressed, self)?;
        compressed.finish()?;
        Ok(())
    }
}

/// The particles of what shots strike (IPCT models), and their textures one after another in one
/// file: a file's opening costs the Vita's card some 57 ms.
pub const IMPACT_FILE: &str = "combat/impact_fx.json.gz";
pub const IMPACT_PACK: &str = "combat/impact_tex.pack";

/// What [`IMPACT_FILE`] holds.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ImpactCatalog {
    /// The impact data set of each weapon.
    pub weapons: BTreeMap<u32, u32>,
    /// Each set's bursts by material.
    pub sets: BTreeMap<u32, BTreeMap<String, Burst>>,
    pub models: Vec<Vec<Emitter>>,
    /// Name, offset and length in [`IMPACT_PACK`].
    pub textures: Vec<(String, u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Burst {
    pub model: usize,
    /// The way its Z axis points: 0 the surface's normal, 1 back along the shot, 2 the shot thrown
    /// back by the surface.
    pub way: u8,
}

impl Burst {
    /// The way its Z axis points for a shot going along `dir` that struck a surface facing
    /// `normal` (Projectile::SpawnCollisionEffects @fnv 0x009c20e0, staging/blk_009c0000_od.cpp).
    pub fn axis(&self, dir: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let back = dir.map(|v| -v);
        match self.way {
            1 => back,
            2 => { let k = 2.0 * dot(normal, back); std::array::from_fn(|i| normal[i] * k - back[i]) }
            _ => normal,
        }
    }
}

impl ImpactCatalog {
    pub fn read(file: impl std::io::Read) -> serde_json::Result<Self> {
        let mut read: Self = serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))?;
        fit(&mut read.models);
        Ok(read)
    }

    pub fn write(&self, file: impl std::io::Write) -> std::io::Result<()> {
        let mut compressed = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        serde_json::to_writer(&mut compressed, self)?;
        compressed.finish()?;
        Ok(())
    }

    /// The burst of `weapon`'s shot on `material`.
    pub fn of(&self, weapon: u32, material: &str) -> Option<Burst> {
        self.sets.get(self.weapons.get(&weapon)?)?.get(material).copied()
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
    /// Its gravity is the world's, however the model is turned (an add-on node's particles
    /// live in the world, not in the model).
    #[serde(default)]
    pub upright: bool,
    /// Not particles but one small shape, shown once for the life of its first frame.
    #[serde(default)]
    pub mesh: Option<Shape>,
}

/// A few triangles that an impact shows for a moment (its flash, jet or splash).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    /// Three a triangle: the place in the shape, the place in the picture, the colour.
    pub corners: Vec<([f32; 3], [f32; 2], [f32; 4])>,
    /// How it stands in the model over its life, evenly spaced: three columns and the place.
    pub poses: Vec<[f32; 12]>,
    /// It turns to the camera about this point of the model (its Z to the eye, its Y up); the
    /// poses are then from there.
    pub faces: Option<[f32; 3]>,
    /// It turns to the camera only about this direction of the model, its Y
    /// (NiBillboardNode ROTATE_ABOUT_UP: a jet stands off the wall it leaves).
    #[serde(default)]
    pub up: Option<[f32; 3]>,
}

impl Shape {
    /// The most triangles of one.
    pub const MOST: usize = 64;

    /// Its pose at `life` (0..1).
    pub fn pose(&self, life: f32) -> [f32; 12] {
        let at = life.clamp(0.0, 1.0) * self.poses.len().saturating_sub(1) as f32;
        let Some(a) = self.poses.get(at as usize) else { return [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.] };
        let b = self.poses.get(at as usize + 1).unwrap_or(a);
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * at.fract())
    }
}

#[cfg(test)]
mod shape_tests {
    use super::Shape;

    #[test]
    fn a_pose_lies_between_its_neighbours() {
        let pose = |v: f32| [v; 12];
        let s = Shape { corners: Vec::new(), poses: vec![pose(0.0), pose(1.0), pose(3.0)], faces: None, up: None };
        assert_eq!((s.pose(0.0)[0], s.pose(0.25)[0], s.pose(0.75)[5], s.pose(1.0)[11], s.pose(9.0)[0]), (0.0, 0.5, 2.0, 3.0, 3.0));
        assert_eq!(Shape { poses: Vec::new(), ..s }.pose(0.5)[0], 1.0);
    }
}

#[cfg(test)]
mod placed_tests {
    use super::{Burst, PlacedSystems};

    #[test]
    fn a_burst_points_off_the_wall_back_at_the_gun_or_away_as_the_shot_would_bounce() {
        let (dir, up) = ([0.6, 0.0, -0.8], [0.0, 0.0, 1.0]);
        let at = |way| Burst { model: 0, way }.axis(dir, up);
        assert_eq!(at(0), up);
        assert_eq!(at(1), [-0.6, 0.0, 0.8]);
        assert!(at(2).iter().zip([0.6, 0.0, 0.8]).all(|(a, b)| (a - b).abs() < 1e-6), "{:?}", at(2));
    }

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
