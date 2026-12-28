//! Grass: the plants a landscape texture grows (LTEX GNAM -> GRAS), baked into the cells.
//!
//! Where they stand follows NVForever's `fnv_world::grass` (docs/spec-notes/grass.md §4; the
//! game's own generator is not known) with the game's `[Grass]` settings of
//! `Fallout_default.ini`. A plant is drawn as two crossed cards of its model's upright picture
//! [design: the models have up to 168 vertices, a cell up to 2,600 plants], lit like the ground
//! under it [grass.md §5 "Light"].

use nvv_esm::typed::Land;
use nvv_esm::RecordData;
use nvv_mesh::Part;

const CELL: f32 = 4096.0;
const SPACING: f32 = 128.0;
const SIDE: usize = 33;
const QUAD: usize = 17;
/// `iMinGrassSize`.
const SQUARE: f64 = 80.0;
/// `iMaxGrassTypesPerTexure`.
pub const TYPES: usize = 2;
/// Plants kept in a cell; thinned evenly above it [design].
pub const MOST: usize = 1200;
/// Grass takes more of the sky's light and less of the sun's than the ground: its brightest
/// tenth is (143, 122, 74) where lit like the ground it is (165, 133, 72) [grass.md §5].
const LIGHT: [f32; 3] = [0.87, 0.92, 1.0];

/// A grass type (GRAS DATA) [grass.md §2] and how it is drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kind {
    pub form: u32,
    pub model: String,
    pub density: u8,
    pub slope: [u8; 2],
    pub water_distance: u16,
    pub water_rule: u32,
    pub position_range: f32,
    pub height_range: f32,
    pub color_range: f32,
    pub uniform: bool,
    pub fit: bool,
}

impl Kind {
    pub fn of(r: &RecordData, form: u32) -> Option<Kind> {
        let d = r.find(b"DATA").filter(|d| d.len() >= 29)?;
        let f = |o: usize| f32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        let model: String = r.find(b"MODL")?.iter().take_while(|&&b| b != 0).map(|&b| (b as char).to_ascii_lowercase()).collect();
        let flags = d[28];
        Some(Kind {
            form,
            model: format!("meshes\\{}", model.trim().replace('/', "\\").trim_start_matches('\\')),
            density: d[0],
            slope: [d[1], d[2]],
            water_distance: u16::from_le_bytes([d[4], d[5]]),
            water_rule: u32::from_le_bytes([d[8], d[9], d[10], d[11]]),
            position_range: f(12),
            height_range: f(16),
            color_range: f(20),
            uniform: flags & 2 != 0,
            fit: flags & 4 != 0,
        })
    }

    /// The eight water rules in stored order [grass.md §4 step 5].
    fn allows(&self, height: f32, water: Option<f32>) -> bool {
        let Some(w) = water else { return !matches!(self.water_rule, 2 | 3) };
        let (d, amount) = (height - w, self.water_distance as f32);
        match self.water_rule {
            0 => d >= amount,
            1 => d >= 0.0 && d <= amount,
            2 => -d >= amount,
            3 => d <= 0.0 && -d <= amount,
            4 => d.abs() >= amount,
            5 => d.abs() <= amount,
            6 => d <= amount,
            _ => -d <= amount,
        }
    }
}

/// One plant: its kind (index), place in the cell from its south-west corner, the ground's
/// normal, its turn, its scale across and up, and its shade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plant {
    pub kind: usize,
    pub at: [f32; 3],
    pub normal: [f32; 3],
    pub yaw: f32,
    pub scale: [f32; 2],
    pub shade: f32,
}

/// The plants of a cell. `grows`: per landscape texture, the kinds it grows (indices).
pub fn place(land: &Land, grid: (i32, i32), hidden: u32, water: Option<f32>, kinds: &[Kind], grows: &[(u32, Vec<usize>)]) -> Vec<Plant> {
    let Some(heights) = land.heights.as_deref().filter(|h| h.len() == SIDE * SIDE) else { return Vec::new() };
    let sheets: [Vec<(u32, Option<Box<[f32]>>)>; 4] = std::array::from_fn(|q| {
        let mut out = vec![(land.base[q], None)];
        let mut layers: Vec<_> = land.layers.iter().filter(|l| l.quadrant as usize == q).collect();
        layers.sort_by_key(|l| l.layer);
        for l in layers {
            let mut a = vec![0.0f32; QUAD * QUAD];
            for &(p, o) in &l.alpha {
                if let Some(v) = a.get_mut(p as usize) {
                    *v = o.clamp(0.0, 1.0);
                }
            }
            out.push((l.texture, Some(a.into_boxed_slice())));
        }
        out
    });
    let origin = (grid.0 as f64 * CELL as f64, grid.1 as f64 * CELL as f64);
    let first = |o: f64| (o / SQUARE - 0.5).ceil() as i32;
    let last = |o: f64| ((o + CELL as f64) / SQUARE - 0.5).ceil() as i32;
    let mut out = Vec::new();
    for gj in first(origin.1)..last(origin.1) {
        for gi in first(origin.0)..last(origin.0) {
            let (cx, cy) = (((gi as f64 + 0.5) * SQUARE - origin.0) as f32, ((gj as f64 + 0.5) * SQUARE - origin.1) as f32);
            for (texture, own) in grows {
                for &kind in own {
                    let g = &kinds[kind];
                    let seed = g.form ^ texture.rotate_left(16);
                    if unit(gi, gj, seed, 0) >= g.density.min(100) as f32 / 100.0 {
                        continue;
                    }
                    let r = g.position_range.max(0.0);
                    let x = (cx + (unit(gi, gj, seed, 1) * 2.0 - 1.0) * r).clamp(0.0, CELL);
                    let y = (cy + (unit(gi, gj, seed, 2) * 2.0 - 1.0) * r).clamp(0.0, CELL);
                    let q = usize::from(y >= CELL / 2.0) * 2 + usize::from(x >= CELL / 2.0);
                    if hidden >> q & 1 != 0 || share(&sheets[q], *texture, x - (q % 2) as f32 * CELL / 2.0, y - (q / 2) as f32 * CELL / 2.0) <= 0.0 {
                        continue;
                    }
                    let z = height(heights, x, y);
                    if !g.allows(z, water) {
                        continue;
                    }
                    let normal = normal(land, heights, x, y);
                    let slope = normal[2].clamp(-1.0, 1.0).acos().to_degrees();
                    if slope < g.slope[0] as f32 || slope > g.slope[1] as f32 {
                        continue;
                    }
                    let up = (1.0 + (unit(gi, gj, seed, 3) * 2.0 - 1.0) * g.height_range).max(0.05);
                    out.push((unit(gi, gj, seed, 6), Plant {
                        kind,
                        at: [x, y, z],
                        normal,
                        yaw: unit(gi, gj, seed, 4) * std::f32::consts::TAU,
                        scale: [if g.uniform { up } else { 1.0 }, up],
                        shade: (1.0 - unit(gi, gj, seed, 5) * g.color_range.max(0.0)).clamp(0.0, 1.0),
                    }));
                }
            }
        }
    }
    let keep = MOST as f32 / out.len().max(1) as f32;
    out.into_iter().filter(|p| p.0 < keep).map(|p| p.1).collect()
}

/// How much of `texture` shows at a quadrant's (x, y): a layer hides what lies under it.
fn share(sheets: &[(u32, Option<Box<[f32]>>)], texture: u32, x: f32, y: f32) -> f32 {
    if !sheets.iter().any(|s| s.0 == texture) {
        return 0.0;
    }
    let (c, r, fu, fv) = square(x, y, QUAD);
    let (mut through, mut share) = (1.0f32, 0.0f32);
    for (t, grid) in sheets.iter().rev() {
        let a = grid.as_deref().map_or(1.0, |g| blend(|r, c| g[r * QUAD + c], r, c, fu, fv));
        if *t == texture {
            share += through * a;
        }
        through *= 1.0 - a;
        if through <= 0.0 {
            break;
        }
    }
    share
}

fn square(x: f32, y: f32, side: usize) -> (usize, usize, f32, f32) {
    let max = (side - 1) as f32;
    let (u, v) = ((x / SPACING).clamp(0.0, max), (y / SPACING).clamp(0.0, max));
    let (c, r) = ((u as usize).min(side - 2), (v as usize).min(side - 2));
    (c, r, u - c as f32, v - r as f32)
}

fn blend(a: impl Fn(usize, usize) -> f32, r: usize, c: usize, fu: f32, fv: f32) -> f32 {
    (a(r, c) * (1.0 - fu) + a(r, c + 1) * fu) * (1.0 - fv) + (a(r + 1, c) * (1.0 - fu) + a(r + 1, c + 1) * fu) * fv
}

/// The land's height as drawn: squares split along the south-west to north-east diagonal.
fn height(h: &[f32], x: f32, y: f32) -> f32 {
    let (c, r, u, v) = square(x, y, SIDE);
    let at = |r: usize, c: usize| h[r * SIDE + c];
    let (sw, ne) = (at(r, c), at(r + 1, c + 1));
    if u >= v { sw + (at(r, c + 1) - sw) * u + (ne - at(r, c + 1)) * v } else { sw + (at(r + 1, c) - sw) * v + (ne - at(r + 1, c)) * u }
}

fn normal(land: &Land, h: &[f32], x: f32, y: f32) -> [f32; 3] {
    let (c, r, u, v) = square(x, y, SIDE);
    let n: [f32; 3] = match land.normals.as_deref().filter(|n| n.len() == SIDE * SIDE) {
        Some(n) => std::array::from_fn(|i| blend(|r, c| n[r * SIDE + c][i] as f32, r, c, u, v)),
        None => {
            let at = |r: usize, c: usize| h[r * SIDE + c];
            [(at(r, c) - at(r, c + 1)) / SPACING, (at(r, c) - at(r + 1, c)) / SPACING, 1.0]
        }
    };
    let l = n.iter().map(|k| k * k).sum::<f32>().sqrt();
    if l > 1e-6 && n[2] > 0.0 { n.map(|k| k / l) } else { [0.0, 0.0, 1.0] }
}

/// A repeatable number in 0..1 for a square, a kind and a purpose (`fnv_world::grass`).
fn unit(a: i32, b: i32, c: u32, salt: u32) -> f32 {
    let mut h = 0x9E37_79B9u32;
    for v in [a as u32, b as u32, c, salt] {
        h ^= v.wrapping_mul(0x85EB_CA6B);
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xE654_6B64);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    ((h ^ (h >> 16)) >> 8) as f32 / (1u32 << 24) as f32
}

/// A plant's picture: how wide and high its card is, the card's place in the texture (left,
/// top, right, bottom as the plant stands; `lying`: the plant grows along the sheet, `uv` then
/// holds its sides and ends as (one side, top, other side, foot) with u and v exchanged), and
/// the model's colours at its foot and its top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub width: f32,
    pub height: f32,
    pub uv: [f32; 4],
    pub lying: bool,
    pub shade: [f32; 2],
}

impl Card {
    /// Its place in the sheet: left, top, right, bottom.
    pub fn rect(&self) -> [f32; 4] {
        let (a, b) = ([self.uv[0], self.uv[2]], [self.uv[1].min(self.uv[3]), self.uv[1].max(self.uv[3])]);
        if self.lying { [b[0], a[0], b[1], a[1]] } else { [a[0], b[0], a[1], b[1]] }
    }

    /// Ends it lower by the share `over` gives for its place and the side of it its top is at
    /// ([`crate::cutout::foreign_top`]); the plant stays as large as it was.
    pub fn trim(&mut self, over: impl FnOnce([f32; 4], usize) -> f32) {
        let side = usize::from(!self.lying) + if self.uv[1] > self.uv[3] { 2 } else { 0 };
        let off = over(self.rect(), side);
        self.uv[1] += (self.uv[3] - self.uv[1]) * off;
        self.height *= 1.0 - off;
    }
}

/// How near the sheet's edges a card's picture may come: a texture repeats, and the roots of
/// the plant at the sheet's foot showed as dark strips over the tops of those at its head.
const RIM: f32 = 0.016;

/// The upright pictures of a grass model, one or two: of the pictures its triangles show
/// (triangles whose places in the texture overlap), those with the most upright surface. What
/// reaches past the texture's edge is empty there [grass.md §5 "Texture edges"] and cut off.
pub fn cards(p: &Part) -> Vec<Card> {
    let n = p.indices.len() / 3;
    if p.uvs.len() < p.positions.len() || n == 0 {
        return Vec::new();
    }
    let corner = |t: usize| -> [usize; 3] { std::array::from_fn(|k| p.indices[t * 3 + k] as usize) };
    let rect = |t: usize| corner(t).iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |r, &i| {
        let u = p.uvs[i];
        [r[0].min(u[0]), r[1].min(u[1]), r[2].max(u[0]), r[3].max(u[1])]
    });
    // Pictures: groups of triangles, joined while their rectangles overlap.
    let mut groups: Vec<([f32; 4], Vec<usize>)> = Vec::new();
    const EDGE: f32 = 0.015;
    for t in 0..n {
        let (mut r, mut own) = (rect(t), vec![t]);
        while let Some(k) = groups.iter().position(|(g, _)| r[0] + EDGE < g[2] && g[0] + EDGE < r[2] && r[1] + EDGE < g[3] && g[1] + EDGE < r[3]) {
            let (g, more) = groups.swap_remove(k);
            r = [r[0].min(g[0]), r[1].min(g[1]), r[2].max(g[2]), r[3].max(g[3])];
            own.extend(more);
        }
        groups.push((r, own));
    }
    let upright = |t: usize| {
        let [a, b, c] = corner(t).map(|i| p.positions[i]);
        let (e, f): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i]));
        let n = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2]];
        (n[0] * n[0] + n[1] * n[1]).sqrt()
    };
    let mut found: Vec<_> = groups.into_iter().map(|(r, own)| (own.iter().map(|&t| upright(t)).sum::<f32>(), r, own)).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let most = found.first().map_or(0.0, |f| f.0);
    found.iter().take(2).filter(|f| f.0 >= most * 0.35).filter_map(|(_, r, own)| picture(p, *r, own)).collect()
}

/// The card of one picture: the triangles `own` of `p`, `r` their place in the texture.
fn picture(p: &Part, r: [f32; 4], own: &[usize]) -> Option<Card> {
    let corner = |t: usize| -> [usize; 3] { std::array::from_fn(|k| p.indices[t * 3 + k] as usize) };
    let at: Vec<usize> = own.iter().flat_map(|&t| corner(t)).collect();
    let bound = |k: usize| at.iter().map(|&i| p.positions[i][k]).fold((f32::MAX, f32::MIN), |b, v| (b.0.min(v), b.1.max(v)));
    let (x, y, z) = (bound(0), bound(1), bound(2));
    let mid = (z.0 + z.1) * 0.5;
    let mean = |up: bool, f: &dyn Fn(usize) -> f32| {
        let v: Vec<f32> = at.iter().filter(|&&i| (p.positions[i][2] >= mid) == up).map(|&i| f(i)).collect();
        v.iter().sum::<f32>() / v.len().max(1) as f32
    };
    // Along the sheet's height or its width, by which goes with the plant's (`nvgreengrass`,
    // `nvseagrass01` hold plants lying on their sides).
    let goes = |k: usize| {
        let (a, b) = (mean(true, &|i| p.uvs[i][k]), mean(false, &|i| p.uvs[i][k]));
        ((a - b) / (r[k + 2] - r[k]).max(1e-6), a > b)
    };
    let (across, along) = (goes(0), goes(1));
    let lying = across.0.abs() > along.0.abs();
    let r = if lying { [r[1], r[0], r[3], r[2]] } else { r };
    // The picture's top is where the higher corners are.
    let (cut, full) = (r.map(|k| k.clamp(RIM, 1.0 - RIM)), [r[2] - r[0], r[3] - r[1]]);
    let kept = [(cut[2] - cut[0]) / full[0].max(1e-6), (cut[3] - cut[1]) / full[1].max(1e-6)];
    let flipped = if lying { across.1 } else { along.1 };
    let shade = |i: usize| p.colors.get(i).map_or(1.0, |c| c[0] as f32 / 255.0);
    let low = at.iter().map(|&i| shade(i)).fold(1.0, f32::min);
    Some(Card {
        width: ((x.1 - x.0) + (y.1 - y.0)) * 0.5 * kept[0],
        height: z.1 * kept[1],
        uv: if flipped { [cut[0], cut[3], cut[2], cut[1]] } else { cut },
        lying,
        shade: [low, mean(true, &shade)],
    })
    .filter(|c| c.width > 1.0 && c.height > 1.0)
}

/// Adds the plant's two crossed cards to `part` (in the cell, from its south-west corner): one
/// of each of its pictures, or both of the only one.
pub fn draw(part: &mut Part, p: &Plant, cards: &[Card], fit: bool) {
    let up = if fit { p.normal } else { [0.0, 0.0, 1.0] };
    let (s, co) = p.yaw.sin_cos();
    // Two level directions, made square to `up`.
    let along = |d: [f32; 2]| {
        let k = d[0] * up[0] + d[1] * up[1];
        let v = [d[0] - up[0] * k, d[1] - up[1] * k, -up[2] * k];
        let l = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-4);
        v.map(|x| x / l)
    };
    for (d, c) in [[co, s], [-s, co]].into_iter().zip(cards.iter().cycle()) {
        let (w, h) = (c.width * 0.5 * p.scale[0], c.height * p.scale[1]);
        let d = along(d);
        let base = part.positions.len() as u32;
        for (a, b, u, v, shade) in [(-w, 0.0, c.uv[0], c.uv[3], c.shade[0]), (w, 0.0, c.uv[2], c.uv[3], c.shade[0]), (w, h, c.uv[2], c.uv[1], c.shade[1]), (-w, h, c.uv[0], c.uv[1], c.shade[1])] {
            // The foot a little in the ground, which is not flat under a card.
            part.positions.push(std::array::from_fn(|i| p.at[i] + d[i] * a + up[i] * b - if i == 2 { 2.0 } else { 0.0 }));
            part.normals.push(p.normal);
            part.uvs.push(if c.lying { [v, u] } else { [u, v] });
            let k = shade * p.shade * 255.0;
            part.colors.push([(k * LIGHT[0]) as u8, (k * LIGHT[1]) as u8, (k * LIGHT[2]) as u8, 255]);
        }
        part.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_esm::typed::LandLayer;

    fn land() -> Land {
        Land { heights: Some(vec![100.0; SIDE * SIDE].into()), base: [0x10, 0x10, 0x20, 0], ..Default::default() }
    }

    fn kind(density: u8) -> Kind {
        Kind { form: 0x700, density, slope: [0, 90], position_range: 20.0, height_range: 0.3, color_range: 0.2, uniform: true, ..Default::default() }
    }

    #[test]
    fn plants_stand_where_their_texture_shows() {
        let grows = [(0x10, vec![0])];
        let all = place(&land(), (-3, 2), 0, None, &[kind(30)], &grows);
        // Half a cell of 51.2 squares a side, three squares in ten.
        assert!((330..460).contains(&all.len()), "{}", all.len());
        assert!(all.iter().all(|p| p.at[1] <= 2048.0 && p.at[2] == 100.0 && (0.7..=1.3).contains(&p.scale[1])));
        assert_eq!(all, place(&land(), (-3, 2), 0, None, &[kind(30)], &grows));
        // Another texture laid over a quadrant, and a quadrant that is not drawn.
        let mut covered = land();
        covered.layers.push(LandLayer { quadrant: 0, layer: 0, texture: 0x20, alpha: (0..289).map(|k| (k, 1.0)).collect() });
        assert!(place(&covered, (-3, 2), 0, None, &[kind(30)], &grows).iter().all(|p| p.at[0] >= 2048.0));
        assert!(place(&land(), (-3, 2), 2, None, &[kind(30)], &grows).iter().all(|p| p.at[0] < 2048.0));
        // Under water, and thinned.
        assert!(place(&land(), (-3, 2), 0, Some(200.0), &[kind(30)], &grows).is_empty());
        let full = place(&land(), (-3, 2), 0, None, &[kind(100), Kind { form: 0x701, ..kind(100) }], &[(0x10, vec![0, 1])]).len();
        assert!((MOST - 120..=MOST + 120).contains(&full), "{full}");
    }

    #[test]
    fn a_card_shows_the_models_upright_picture() {
        // Two upright quads with the picture on the left half of the sheet, reaching past its
        // top, and a flat one with another picture.
        let mut p = Part::default();
        let mut quad = |v: [[f32; 3]; 4], uv: [f32; 4]| {
            let b = p.positions.len() as u32;
            p.positions.extend(v);
            p.uvs.extend([[uv[0], uv[3]], [uv[2], uv[3]], [uv[2], uv[1]], [uv[0], uv[1]]]);
            p.colors.extend([[100, 100, 100, 0], [100, 100, 100, 0], [255; 4], [255; 4]]);
            p.indices.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
        };
        quad([[-30.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 0.0, 80.0], [-30.0, 0.0, 80.0]], [0.0, -0.1, 0.5, 0.4]);
        quad([[0.0, -30.0, 0.0], [0.0, 30.0, 0.0], [0.0, 30.0, 80.0], [0.0, -30.0, 80.0]], [0.0, -0.1, 0.5, 0.4]);
        quad([[-50.0, -50.0, 1.0], [50.0, -50.0, 1.0], [50.0, 50.0, 1.0], [-50.0, 50.0, 1.0]], [0.5, 0.5, 1.0, 1.0]);
        let found = cards(&p);
        assert_eq!(found.len(), 1);
        let c = found[0];
        assert_eq!((c.uv, c.lying), ([RIM, RIM, 0.5, 0.4], false));
        assert!((c.width - 60.0 * (0.5 - RIM) / 0.5).abs() < 0.1 && (c.height - 80.0 * (0.4 - RIM) / 0.5).abs() < 0.1, "{c:?}");
        assert!(c.shade[0] < 0.4 && c.shade[1] == 1.0);
        let mut out = Part::default();
        draw(&mut out, &Plant { kind: 0, at: [5.0, 6.0, 7.0], normal: [0.0, 0.0, 1.0], yaw: 0.0, scale: [1.0, 1.0], shade: 1.0 }, &found, true);
        assert_eq!((out.positions.len(), out.indices.len()), (8, 12));
        assert!((out.positions[2][2] - (5.0 + c.height)).abs() < 0.1 && (out.positions[2][0] - (5.0 + c.width * 0.5)).abs() < 0.1);
    }

    #[test]
    fn a_plant_lying_in_its_sheet_stands_up() {
        // Its foot at the sheet's right edge, its tip to the left (`nvgreengrass`).
        let mut p = Part::default();
        p.positions.extend([[-30.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 0.0, 80.0], [-30.0, 0.0, 80.0]]);
        p.uvs.extend([[1.0, 0.1], [1.0, 0.7], [0.5, 0.7], [0.5, 0.1]]);
        p.indices.extend([0, 1, 2, 0, 2, 3]);
        let found = cards(&p);
        let mut out = Part::default();
        draw(&mut out, &Plant { kind: 0, at: [0.0; 3], normal: [0.0, 0.0, 1.0], yaw: 0.0, scale: [1.0, 1.0], shade: 1.0 }, &found, true);
        assert!(found[0].lying);
        for (at, uv) in out.positions.iter().zip(&out.uvs) {
            let foot = at[2] < 10.0;
            assert!((uv[0] - if foot { 1.0 - RIM } else { 0.5 }).abs() < 1e-3, "{at:?} {uv:?}");
        }
    }
}
