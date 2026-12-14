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

/// The landscape's parts, each with its layer (-1 the base).
/// `textures`: resolves a LTEX FormID (0 = none) to a diffuse texture path.
pub fn cell_parts(land: &Land, grid: (i32, i32), textures: &dyn Fn(u32) -> Option<String>) -> Vec<(i16, Part)> {
    let Some(heights) = land.heights.as_ref() else { return Vec::new() };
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

    // One 17 × 17 quadrant mesh with a per-vertex alpha.
    let quad_part = |q: usize, alpha_of: &dyn Fn(usize, usize) -> u8, texture: Option<String>, mode: Alpha| -> Part {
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
    };

    let mut layers: Vec<_> = land.layers.iter().collect();
    layers.sort_by_key(|l| (l.quadrant, l.layer));
    let mut parts = Vec::new();
    for q in 0..4 {
        let base = textures(land.base[q]).or_else(|| Some(DEFAULT_TEXTURE.to_string()));
        // The quadrant's sheets from the ground up: its base, then its layers.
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
        // Of each triangle only what shows is drawn: from its topmost sheet that hides all
        // below it, which needs no blending, up, without those that are clear there.
        let full = |o: &[u8; 17 * 17], t: &[u32]| t.iter().all(|&i| o[i as usize] == 255);
        for (n, (layer, texture, opacity)) in sheets.iter().enumerate() {
            let part = quad_part(q, &|c, r| opacity[r * 17 + c], texture.clone(), Alpha::Blend);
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
}
