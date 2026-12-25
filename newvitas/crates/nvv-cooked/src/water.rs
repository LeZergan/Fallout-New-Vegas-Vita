//! A worldspace's water surfaces as cooked for the Vita (`water/water.txt`): the water types it
//! uses and every exterior cell whose water lies above some of its land. A cell has water
//! when CELL DATA bit 1 is set, at XCLW or else the worldspace's default height (WRLD DNAM),
//! of type XCWT or else WRLD NAM2 [hypothesis: NVForever world.md §6 "Water"].

use crate::interiors::Place;
use std::io;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterLook {
    pub name: String,
    pub shallow: [u8; 3],
    pub deep: [u8; 3],
    pub reflection: [u8; 3],
    /// Whether it reflects the sky (WATR FNAM bit 1); otherwise its reflection colour.
    pub reflective: bool,
    pub reflectivity: f32,
    pub fresnel: f32,
    /// Above-water fog amount: how opaque the deep colour is (0-1).
    pub fog_amount: f32,
    pub shininess: f32,
    /// Cooked noise texture name.
    pub noise_texture: Option<String>,
    /// Units per noise texture repeat.
    pub noise_uv_scale: f32,
    /// Noise layers: wind direction (degrees) and speed.
    pub wind_direction: [f32; 3],
    pub wind_speed: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterCell {
    pub grid: (i32, i32),
    pub height: f32,
    /// Index into [`WaterData::types`].
    pub look: u16,
}

/// A placed water (a reference to a placeable water, PWAT): its surface as drawn and the box
/// the player swims in, whose top is the surface (NVForever fnv-phys water.rs
/// `PlacedWater`; `TESObjectCELL::GetWaterHeight` @fnv 0x00547250 walks the same references).
#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub form_id: u32,
    pub place: Place,
    /// Index into [`WaterData::types`].
    pub look: u16,
    /// Disabled at the start of the game.
    pub off: bool,
    pub centre: [f32; 3],
    /// Column `i` is the box's axis `i` (row-major).
    pub rotation: [f32; 9],
    /// Half extents along the axes; zero without a volume (seen, not swum in).
    pub half: [f32; 3],
    /// The surface's triangles, three corners each, in the world.
    pub corners: Vec<[f32; 3]>,
}

impl Pool {
    /// The highest point of the box.
    pub fn surface(&self) -> f32 {
        self.centre[2] + (0..3).map(|i| (self.rotation[6 + i] * self.half[i]).abs()).sum::<f32>()
    }

    /// Whether the point lies over or in the box: in its footprint, not below its bottom.
    pub fn holds_below(&self, p: [f32; 3]) -> bool {
        let d = [p[0] - self.centre[0], p[1] - self.centre[1], p[2] - self.centre[2]];
        let r = &self.rotation;
        let l = [0, 1, 2].map(|i| r[i] * d[0] + r[3 + i] * d[1] + r[6 + i] * d[2]);
        self.half[0] > 0.0 && l[0].abs() <= self.half[0] && l[1].abs() <= self.half[1] && l[2] >= -self.half[2]
    }
}

/// How deep the land lies under the cells' water (`water/depth.nvd`): a tile of
/// [`DepthMap::TILE`] squared for each of [`WaterData::cells`], in their order, one byte a point
/// from the cell's south-west corner to its north-east one.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthMap {
    pub tiles: Vec<u8>,
}

impl DepthMap {
    pub const FILE: &'static str = "water/depth.nvd";
    pub const TILE: usize = 17;
    /// The deepest told apart; a byte is the root of the share, finest at the shore.
    pub const DEEPEST: f32 = 1024.0;

    pub fn encode(depth: f32) -> u8 {
        ((depth / Self::DEEPEST).clamp(0.0, 1.0).sqrt() * 255.0).round() as u8
    }

    /// The tile of a cell whose land has `heights` (33 x 33, 128 units apart) under `water`.
    pub fn tile(heights: Option<&[f32]>, water: f32) -> Vec<u8> {
        (0..Self::TILE * Self::TILE).map(|i| {
            let (x, y) = (i % Self::TILE * 2, i / Self::TILE * 2);
            heights.and_then(|h| h.get(y * 33 + x)).map_or(255, |h| Self::encode(water - h))
        }).collect()
    }

    pub fn write(&self) -> Vec<u8> {
        let mut out = b"NVD1".to_vec();
        out.extend(((self.tiles.len() / (Self::TILE * Self::TILE)) as u32).to_le_bytes());
        out.extend(&self.tiles);
        out
    }

    pub fn read(bytes: &[u8]) -> Option<DepthMap> {
        let count = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
        let tiles = bytes.get(8..)?;
        (bytes.starts_with(b"NVD1") && count.checked_mul(Self::TILE * Self::TILE)? == tiles.len()).then(|| DepthMap { tiles: tiles.to_vec() })
    }
}

#[cfg(test)]
mod depth_tests {
    use super::DepthMap;

    #[test]
    fn a_tile_goes_from_the_shore_down_and_comes_back_whole() {
        let land: Vec<f32> = (0..33 * 33).map(|i| 100.0 - (i % 33) as f32 * 32.0).collect();
        let tile = DepthMap::tile(Some(&land), 100.0);
        assert_eq!((tile[0], tile[16], tile[17]), (0, 255, 0));
        assert_eq!(tile[4], DepthMap::encode(256.0));
        assert!(DepthMap::tile(None, 0.0).iter().all(|&b| b == 255));
        let map = DepthMap { tiles: tile };
        assert_eq!(DepthMap::read(&map.write()), Some(map.clone()));
        assert_eq!(DepthMap::read(&map.write()[..200]), None);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterData {
    pub types: Vec<WaterLook>,
    pub cells: Vec<WaterCell>,
    /// Placed waters of every place (`water/placed.txt`, a file of its own).
    pub pools: Vec<Pool>,
}

impl WaterData {
    pub fn write(&self) -> String {
        let mut o = String::from("NVW1\n");
        for t in &self.types {
            o += &format!(
                "type {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                t.name,
                t.shallow[0], t.shallow[1], t.shallow[2],
                t.deep[0], t.deep[1], t.deep[2],
                t.reflection[0], t.reflection[1], t.reflection[2],
                t.reflective as u8,
                t.reflectivity,
                t.fresnel,
                t.fog_amount,
                t.shininess,
                t.noise_texture.as_deref().unwrap_or("-"),
                t.noise_uv_scale,
                t.wind_direction[0], t.wind_direction[1], t.wind_direction[2],
                t.wind_speed[0], t.wind_speed[1], t.wind_speed[2],
            );
        }
        for c in &self.cells {
            o += &format!("cell {} {} {} {}\n", c.grid.0, c.grid.1, c.height, c.look);
        }
        for p in &self.pools {
            o += &format!("pool {:08X} {} {} {}", p.form_id, p.place.write(), p.look, p.off as u8);
            for v in p.centre.iter().chain(&p.rotation).chain(&p.half).chain(p.corners.iter().flatten()) {
                o += &format!(" {v}");
            }
            o.push('\n');
        }
        o
    }

    pub fn read(text: &str) -> io::Result<WaterData> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("water.txt: {what}"));
        let mut lines = text.lines();
        if lines.next() != Some("NVW1") {
            return Err(bad("not an NVW1 file"));
        }
        let mut w = WaterData::default();
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).ok_or_else(|| bad(line));
            let byte = |i: usize| f.get(i).and_then(|v| v.parse::<u8>().ok()).ok_or_else(|| bad(line));
            match f.first().copied() {
                Some("type") => w.types.push(WaterLook {
                    name: f.get(1).ok_or_else(|| bad(line))?.to_string(),
                    shallow: [byte(2)?, byte(3)?, byte(4)?],
                    deep: [byte(5)?, byte(6)?, byte(7)?],
                    reflection: [byte(8)?, byte(9)?, byte(10)?],
                    reflective: byte(11)? != 0,
                    reflectivity: num(12)?,
                    fresnel: num(13)?,
                    fog_amount: num(14)?,
                    shininess: num(15)?,
                    noise_texture: f.get(16).filter(|s| **s != "-").map(|s| s.to_string()),
                    noise_uv_scale: num(17)?,
                    wind_direction: [num(18)?, num(19)?, num(20)?],
                    wind_speed: [num(21)?, num(22)?, num(23)?],
                }),
                Some("cell") => w.cells.push(WaterCell {
                    grid: (num(1)? as i32, num(2)? as i32),
                    height: num(3)?,
                    look: num(4)? as u16,
                }),
                Some("pool") => {
                    let v = (5..f.len()).map(num).collect::<io::Result<Vec<f32>>>()?;
                    if v.len() < 15 || (v.len() - 15) % 9 != 0 {
                        return Err(bad(line));
                    }
                    w.pools.push(Pool {
                        form_id: f.get(1).and_then(|s| u32::from_str_radix(s, 16).ok()).ok_or_else(|| bad(line))?,
                        place: f.get(2).filter(|s| s.is_ascii() && !s.is_empty()).and_then(|s| Place::read(s)).ok_or_else(|| bad(line))?,
                        look: num(3)? as u16,
                        off: byte(4)? != 0,
                        centre: [v[0], v[1], v[2]],
                        rotation: std::array::from_fn(|i| v[3 + i]),
                        half: [v[12], v[13], v[14]],
                        corners: v[15..].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
                    });
                }
                Some(_) => return Err(bad(line)),
                None => {}
            }
        }
        if w.cells.iter().map(|c| c.look).chain(w.pools.iter().map(|p| p.look)).any(|l| l as usize >= w.types.len()) {
            return Err(bad("a cell names a missing type"));
        }
        Ok(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let w = WaterData {
            types: vec![WaterLook {
                name: "NVCleanWater".into(),
                shallow: [52, 75, 66],
                deep: [22, 41, 34],
                reflection: [21, 32, 23],
                reflective: true,
                reflectivity: 0.6,
                fresnel: 0.75,
                fog_amount: 0.75,
                shininess: 500.0,
                noise_texture: Some("abc.dds".into()),
                noise_uv_scale: 1000.0,
                wind_direction: [180.0, 10.0, 67.0],
                wind_speed: [0.065, 0.033, 0.029],
            }],
            cells: vec![WaterCell { grid: (13, 9), height: 2600.0, look: 0 }, WaterCell { grid: (-2, 40), height: -2300.0, look: 0 }],
            pools: vec![Pool {
                form_id: 0x12345,
                place: Place::Interior(0x129E5B),
                look: 0,
                off: true,
                centre: [10.0, 20.0, -50.0],
                rotation: [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                half: [100.0, 10.0, 50.0],
                corners: vec![[0.0, 0.0, 0.5], [1.0, 0.0, 0.5], [1.0, 1.0, 0.5]],
            }],
        };
        let p = &w.pools[0];
        // Turned a quarter: long along y. Its top is the surface; under its floor is no water.
        assert_eq!(p.surface(), 0.0);
        assert!(p.holds_below([10.0, 110.0, 30.0]) && !p.holds_below([110.0, 20.0, 0.0]) && !p.holds_below([10.0, 20.0, -101.0]));
        assert_eq!(WaterData::read(&w.write()).unwrap(), w);
    }
}
