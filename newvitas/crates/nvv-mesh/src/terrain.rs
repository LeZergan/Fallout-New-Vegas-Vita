//! LAND → terrain meshes in world space: per quadrant an opaque base part, then one blended
//! part per texture layer (opacity in the vertex alpha). Conventions from NVForever's
//! docs/spec-notes/world.md §3: cells of 4096 units, 33 × 33 vertices 128 units apart, rows
//! south → north, squares split along the south-west → north-east diagonal, quadrants
//! 0 SW / 1 SE / 2 NW / 3 NE with 17 × 17 layer grids, textures repeating every 256 units
//! (u = x / 256, v = y / 256), default texture `dirtwasteland01.dds` for quadrants without one.

use crate::{Alpha, Part};
use nvv_esm::typed::{Land, LAND_SIDE};

pub const CELL_SIZE: f32 = 4096.0;
pub const VERTEX_SPACING: f32 = 128.0;
pub const TEXTURE_REPEAT: f32 = 256.0;
pub const DEFAULT_TEXTURE: &str = "textures\\landscape\\dirtwasteland01.dds";

/// Quadrant origin in the 33 × 33 grid (column, row).
fn quadrant_origin(q: usize) -> (usize, usize) {
    match q {
        0 => (0, 0),
        1 => (16, 0),
        2 => (0, 16),
        _ => (16, 16),
    }
}

/// One 17 × 17 quadrant mesh with a per-vertex alpha.
fn quad_part(land: &Land, heights: &[f32], grid: (i32, i32), q: usize, alpha_of: &dyn Fn(usize, usize) -> u8, texture: Option<String>, mode: Alpha) -> Part {
    let ox = grid.0 as f32 * CELL_SIZE;
    let oy = grid.1 as f32 * CELL_SIZE;

    let vertex = |col: usize, row: usize| -> ([f32; 3], [f32; 3], [f32; 2], [u8; 3]) {
        let i = row * LAND_SIDE + col;
        let x = ox + col as f32 * VERTEX_SPACING;
        let y = oy + row as f32 * VERTEX_SPACING;
        let n = land.normals.as_ref().map_or([0.0, 0.0, 1.0], |n| {
            let v = [n[i][0] as f32, n[i][1] as f32, n[i][2] as f32];
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
            [v[0] / len, v[1] / len, v[2] / len]
        });
        let c = land.colors.as_ref().map_or([255, 255, 255], |c| c[i]);
        ([x, y, heights[i]], n, [x / TEXTURE_REPEAT, y / TEXTURE_REPEAT], c)
    };

    let (c0, r0) = quadrant_origin(q);
    let mut part = Part { texture, alpha: Some(mode), ..Default::default() };
    for r in 0..17 {
        for c in 0..17 {
            let (p, n, uv, col) = vertex(c0 + c, r0 + r);
            part.positions.push(p);
            part.normals.push(n);
            part.uvs.push(uv);
            part.colors.push([col[0], col[1], col[2], alpha_of(c, r)]);
        }
    }
    for r in 0..16u32 {
        for c in 0..16u32 {
            let a = r * 17 + c; // south-west
            let b = a + 1; // south-east
            let d = a + 18; // north-east
            let e = a + 17; // north-west
            part.indices.extend_from_slice(&[a, b, d, a, d, e]);
        }
    }
    part
}

/// A sheet of a quadrant: its layer, texture and opacity by vertex.
type Sheet = (i16, Option<String>, [u8; 17 * 17]);

/// The sheets of a quadrant from the ground up: its base, then its layers.
fn sheets_of(land: &Land, q: usize, textures: &dyn Fn(u32) -> Option<String>) -> Vec<Sheet> {
    let mut layers: Vec<_> = land.layers.iter().collect();
    layers.sort_by_key(|l| (l.quadrant, l.layer));
    let base = textures(land.base[q]).or_else(|| Some(DEFAULT_TEXTURE.to_string()));
    let mut sheets = vec![(-1, base, [255u8; 17 * 17])];
    for l in layers.iter().filter(|l| l.quadrant as usize == q) {
        let mut opacity = [0u8; 17 * 17];
        for &(pos, a) in &l.alpha {
            if (pos as usize) < opacity.len() {
                opacity[pos as usize] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        sheets.push((l.layer, textures(l.texture).or_else(|| Some(DEFAULT_TEXTURE.to_string())), opacity));
    }
    sheets
}

/// How much of each texture shows at vertex `at` of a quadrant.
fn shown(sheets: &[Sheet], at: usize) -> Vec<(&str, f32)> {
    let mut out: Vec<(&str, f32)> = Vec::new();
    for (_, texture, opacity) in sheets {
        let a = opacity[at] as f32 / 255.0;
        out.iter_mut().for_each(|o| o.1 *= 1.0 - a);
        let t = texture.as_deref().unwrap_or(DEFAULT_TEXTURE);
        match out.iter_mut().find(|o| o.0 == t) {
            Some(o) => o.1 += a,
            None => out.push((t, a)),
        }
    }
    out
}

/// How far from a hard edge the other side's ground reaches, in vertices [design].
const SEAM_REACH: usize = 4;
/// Two grounds are different along an edge when this share of what shows differs somewhere.
const SEAM_DIFFERS: f32 = 0.3;
/// The least opacity a strip is worth drawing for: fainter, nobody sees it.
const SEAM_FAINT: u8 = 10;
/// The most grounds a strip carries over.
const SEAM_GROUNDS: usize = 4;

/// The other side's ground carried over the hard edges of a cell's quadrants, both between
/// its own and to the cells beside it (`beside(dx, dy)`): half of it at the edge, none
/// [`SEAM_REACH`] vertices in. The other side does the same, so both show half and half there.
/// The parts lie on the landscape's own vertices, over all its layers ([`cell_parts`]).
pub fn seam_parts(land: &Land, grid: (i32, i32), beside: &dyn Fn(i32, i32) -> Option<std::rc::Rc<Land>>, textures: &dyn Fn(u32) -> Option<String>) -> Vec<(i16, Part)> {
    let Some(heights) = land.heights.as_ref() else { return Vec::new() };
    let own: [Vec<Sheet>; 4] = std::array::from_fn(|q| sheets_of(land, q, textures));
    let mut parts = Vec::new();
    for q in 0..4usize {
        // West, east, south, north: the vertex `k` along the edge and `d` in from it.
        for side in 0..4usize {
            let at = |k: usize, d: usize| match side {
                0 => k * 17 + d,
                1 => k * 17 + 16 - d,
                2 => d * 17 + k,
                _ => (16 - d) * 17 + k,
            };
            // The quadrant across: bit 0 its column, bit 1 its row.
            let across = if side < 2 { q ^ 1 } else { q ^ 2 };
            let inside = match side { 0 => q & 1 == 1, 1 => q & 1 == 0, 2 => q & 2 == 2, _ => q & 2 == 0 };
            let theirs;
            let other = if inside {
                &own[across]
            } else {
                let (dx, dy) = [(-1, 0), (1, 0), (0, -1), (0, 1)][side];
                let Some(l) = beside(dx, dy).filter(|l| l.heights.is_some()) else { continue };
                theirs = sheets_of(&l, across, textures);
                &theirs
            };
            let facing = |k: usize| match side {
                0 => k * 17 + 16,
                1 => k * 17,
                2 => 16 * 17 + k,
                _ => k,
            };
            let mut differs = [0f32; 17];
            let mut weights: Vec<(String, [f32; 17])> = Vec::new();
            for k in 0..17 {
                let (mine, over) = (shown(&own[q], at(k, 0)), shown(other, facing(k)));
                for &(t, w) in &over {
                    differs[k] += (w - mine.iter().find(|m| m.0 == t).map_or(0.0, |m| m.1)).max(0.0);
                    match weights.iter_mut().find(|x| x.0 == t) {
                        Some(x) => x.1[k] = w,
                        None => {
                            let mut a = [0.0; 17];
                            a[k] = w;
                            weights.push((t.to_string(), a));
                        }
                    }
                }
            }
            if differs.iter().all(|d| *d < SEAM_DIFFERS) {
                continue;
            }
            // What shows most where the two differ says what the ground is.
            let over = |w: &(String, [f32; 17])| (0..17).map(|k| w.1[k] * differs[k]).sum::<f32>();
            weights.sort_by(|a, b| over(b).total_cmp(&over(a)));
            weights.truncate(SEAM_GROUNDS);
            weights.retain(|w| over(w) > 0.0);
            for n in 0..weights.len() {
                let mut opacity = [0u8; 17 * 17];
                for k in 0..17 {
                    let all: f32 = weights.iter().map(|w| w.1[k]).sum::<f32>().max(0.01);
                    let share = |n: usize| weights[n].1[k] / all;
                    for d in 0..SEAM_REACH {
                        let t = 1.0 - d as f32 / SEAM_REACH as f32;
                        let all = 0.5 * t * t * (3.0 - 2.0 * t) * (differs[k] * 4.0).min(1.0);
                        // Laid one over the other, they come out by their shares.
                        let later = all * (n + 1..weights.len()).map(share).sum::<f32>();
                        opacity[at(k, d)] = (all * share(n) / (1.0 - later) * 255.0 + 0.5) as u8;
                    }
                }
                if opacity.iter().all(|o| *o < SEAM_FAINT) {
                    continue;
                }
                let mut part = quad_part(land, heights, grid, q, &|c, r| opacity[r * 17 + c], Some(weights[n].0.clone()), Alpha::Blend);
                let shows: Vec<u32> = part.indices.chunks_exact(3).filter(|t| t.iter().any(|&i| opacity[i as usize] > 0)).flatten().copied().collect();
                if !shows.is_empty() {
                    part.indices = shows;
                    parts.push(((100 + side * SEAM_GROUNDS + n) as i16, part));
                }
            }
        }
    }
    parts
}

/// The landscape's parts, each with its layer (-1 the base).
/// `textures`: resolves a LTEX FormID (0 = none) to a diffuse texture path.
pub fn cell_parts(land: &Land, grid: (i32, i32), textures: &dyn Fn(u32) -> Option<String>) -> Vec<(i16, Part)> {
    let Some(heights) = land.heights.as_ref() else { return Vec::new() };
    let mut parts = Vec::new();
    for q in 0..4 {
        let sheets = sheets_of(land, q, textures);
        // Of each triangle only what shows is drawn: from its topmost sheet that hides all
        // below it, which needs no blending, up, without those that are clear there.
        let full = |o: &[u8; 17 * 17], t: &[u32]| t.iter().all(|&i| o[i as usize] == 255);
        for (n, (layer, texture, opacity)) in sheets.iter().enumerate() {
            let part = quad_part(land, heights, grid, q, &|c, r| opacity[r * 17 + c], texture.clone(), Alpha::Blend);
            let (mut solid, mut blended) = (Vec::new(), Vec::new());
            for t in part.indices.chunks_exact(3) {
                if t.iter().all(|&i| opacity[i as usize] == 0) || sheets[n + 1..].iter().any(|s| full(&s.2, t)) {
                    continue;
                }
                if full(opacity, t) { &mut solid } else { &mut blended }.extend_from_slice(t);
            }
            for (indices, alpha) in [(solid, Alpha::Opaque), (blended, Alpha::Blend)] {
                if !indices.is_empty() {
                    parts.push((*layer, Part { indices, alpha: Some(alpha), ..part.clone() }));
                }
            }
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_esm::typed::LandLayer;

    #[test]
    fn a_triangle_is_drawn_from_its_topmost_full_sheet_up() {
        let full = |from: u16| (from..289).map(|i| (i, 1.0)).collect::<Vec<_>>();
        let land = Land {
            heights: Some(vec![0.0; 33 * 33].into()),
            layers: vec![
                LandLayer { quadrant: 0, layer: 1, texture: 2, alpha: full(17 * 8) },
                LandLayer { quadrant: 0, layer: 0, texture: 1, alpha: vec![(0, 0.5)] },
                LandLayer { quadrant: 1, layer: 0, texture: 1, alpha: vec![(3, 0.0)] },
            ],
            ..Default::default()
        };
        let parts = cell_parts(&land, (0, 0), &|l| Some(format!("{l}")));
        let of = |t: &str, a: Alpha| parts.iter().filter(|(_, p)| p.texture.as_deref() == Some(t) && p.alpha == Some(a)).map(|(_, p)| p.indices.len() / 3).sum::<usize>();
        // Rows 8 to 16 of the first quadrant are all layer 1, row 7 blends into it; the first
        // layer shows at one corner, the second quadrant's not at all.
        assert_eq!(of("2", Alpha::Opaque), 8 * 32);
        assert_eq!(of("2", Alpha::Blend), 32);
        assert_eq!(of("1", Alpha::Blend), 2);
        assert_eq!(of("0", Alpha::Opaque), 4 * 512 - 8 * 32);
        assert_eq!(parts.iter().map(|p| p.0).max(), Some(1));
    }

    #[test]
    fn two_grounds_meet_half_and_half() {
        let of = |base: [u32; 4]| Land { heights: Some(vec![0.0; 33 * 33].into()), base, ..Default::default() };
        let name = |l: u32| Some(format!("{l}"));
        // The same ground everywhere, and beside: nothing to do.
        let same = std::rc::Rc::new(of([1; 4]));
        assert!(seam_parts(&same, (0, 0), &|_, _| Some(same.clone()), &name).is_empty());
        // One quarter of another: two edges, a strip on both sides of each.
        let mixed = of([1, 2, 1, 1]);
        let parts = seam_parts(&mixed, (0, 0), &|_, _| None, &name);
        assert_eq!(parts.len(), 4);
        for (_, p) in &parts {
            let east = p.positions[0][0] >= 2048.0 && p.positions[0][1] < 2048.0;
            assert_eq!(p.texture.as_deref(), Some(if east { "1" } else { "2" }));
            // Half at the edge, clear at the reach's end, and no triangle past it.
            assert_eq!(p.colors.iter().map(|c| c[3]).max(), Some(128));
            assert_eq!(p.indices.len(), SEAM_REACH * 16 * 6);
        }
        // Across an edge that is mostly alike, the ground that makes the difference comes over,
        // though others show more in all.
        let mut spotted = of([3, 1, 1, 1]);
        let alike = |quadrant: u8, texture: u32, layer: i16, ks: std::ops::Range<u16>| LandLayer { quadrant, layer, texture, alpha: ks.flat_map(|k| (0..17).map(move |c| (k * 17 + c, 1.0))).collect() };
        for q in [0, 1] {
            spotted.layers.extend([alike(q, 4, 0, 0..6), alike(q, 5, 1, 6..12)]);
        }
        let east: Vec<_> = seam_parts(&spotted, (0, 0), &|_, _| None, &name).into_iter().filter(|(_, p)| p.positions[0][0] >= 2048.0 && p.positions[0][1] < 2048.0 && p.texture.as_deref() == Some("3")).collect();
        assert_eq!(east.len(), 1);
        assert_eq!(east[0].1.colors[14 * 17][3], 128);
        // To the cell beside it, and from there back.
        let two = std::rc::Rc::new(of([2; 4]));
        let out = seam_parts(&same, (0, 0), &|x, y| Some(if (x, y) == (1, 0) { two.clone() } else { same.clone() }), &name);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|(_, p)| p.texture.as_deref() == Some("2") && p.positions.iter().zip(&p.colors).all(|(v, c)| c[3] == 0 || v[0] > 4096.0 - 128.0 * SEAM_REACH as f32)));
    }
}
