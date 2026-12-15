// SPDX-License-Identifier: GPL-3.0-or-later
//! Levels of detail of the actor models (people, creatures, weapons, loose objects): three
//! shorter index lists a batch over the same vertices, so that faces, wounds and skinning,
//! which know the vertices by number, work as before.
//!
//! Why: on the Strip thirteen people were 207k of a picture's 384k triangles, as many far away
//! as near, and each shadow drew its body whole once more (2026-12-15).

use crate::bake::Shapes;
use std::collections::HashMap;
use nvv_cooked::actors::{ModelFile, ACTOR_LOD_ERRORS, ALPHA_CAP, VERTEX_BYTES};

/// A batch under this many triangles is left as it is.
const WORTH: usize = 40;

/// A head's batches keep to this share of the error: lips a unit off let the dark of the mouth
/// out, and a face is what is looked at.
const FACE: f32 = 0.25;

/// The batches that are a head's parts, by the model's key in the pack (`actors/faces.txt`).
pub fn faces(text: &str) -> HashMap<u64, Vec<usize>> {
    let mut out: HashMap<u64, Vec<usize>> = HashMap::new();
    for l in text.lines() {
        let mut w = l.split_whitespace();
        if let (Some(key), Some(batch)) = (w.next().and_then(nvv_cooked::texpak::key_of_any), w.next().and_then(|b| b.parse().ok())) {
            out.entry(key).or_default().push(batch);
        }
    }
    out
}

/// A packed model with its levels, or None when it has them, none are worth it, or it is not
/// a model.
pub fn with_levels(bytes: &[u8], face: &[usize]) -> Option<Vec<u8>> {
    let mut m = ModelFile::from_bytes(bytes).ok()?;
    if !m.levels.is_empty() {
        return None;
    }
    m.levels = levels(&m, face);
    m.levels.iter().flatten().any(|l| !l.is_empty()).then(|| m.to_packed())
}

/// Each batch's levels past the first; an empty one saves too little over the one before.
pub fn levels(m: &ModelFile, face: &[usize]) -> Vec<[Vec<u16>; 3]> {
    let f = |v: &[u8], at: usize| f32::from_le_bytes(v[at..at + 4].try_into().unwrap());
    // Where each bone's vertices are: a vertex is told by the place of its bones as well, so
    // that none stands in for one that moves otherwise.
    let mut at = vec![([0.0f32; 3], 0.0f32); 256];
    for v in m.batches.iter().flat_map(|b| b.vertices.chunks_exact(VERTEX_BYTES)) {
        for k in 0..4 {
            let (slot, w) = (&mut at[v[28 + k] as usize], v[32 + k] as f32);
            (0..3).for_each(|i| slot.0[i] += f(v, i * 4) * w);
            slot.1 += w;
        }
    }
    let at: Vec<[f32; 3]> = at.iter().map(|(p, w)| p.map(|x| x / w.max(1.0))).collect();
    m.batches
        .iter()
        .enumerate()
        .map(|(index, b)| {
            let mut out: [Vec<u16>; 3] = Default::default();
            let n = b.vertices.len() / VERTEX_BYTES;
            // See-through batches are drawn in the order they have; a cap is drawn alone.
            if b.alpha & 0x0F > 1 || b.alpha & ALPHA_CAP != 0 || b.indices.len() < WORTH * 3 || b.indices.iter().any(|&i| i as usize >= n) {
                return out;
            }
            let positions: Vec<[f32; 3]> = b.vertices.chunks_exact(VERTEX_BYTES).map(|v| [f(v, 0), f(v, 4), f(v, 8)]).collect();
            if positions.iter().flatten().any(|p| !p.is_finite()) {
                return out;
            }
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in &positions {
                for k in 0..3 {
                    (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
                }
            }
            let extent = (0..3).map(|k| hi[k] - lo[k]).fold(1.0, f32::max);
            // How long the whole texture is laid on the model, units: what it slides is a
            // distance as any other. A fixed share of the texture smeared the faces' eyes.
            let vertex = |i: u16| &b.vertices[i as usize * VERTEX_BYTES..(i as usize + 1) * VERTEX_BYTES];
            let (mut surface, mut laid) = (0.0f32, 0.0f32);
            for t in b.indices.chunks_exact(3) {
                let [p, q, r] = [t[0], t[1], t[2]].map(vertex);
                let side = |v: &[u8], at: usize| f(v, at) - f(p, at);
                let cross = |a: usize, b: usize| side(q, a) * side(r, b) - side(r, a) * side(q, b);
                surface += (cross(4, 8).powi(2) + cross(8, 0).powi(2) + cross(0, 4).powi(2)).sqrt();
                laid += cross(16, 20).abs();
            }
            let length = (surface / laid.max(1e-6)).sqrt().clamp(1.0, 1000.0);
            let attributes = |error: f32| {
                // Normal, texture coordinates, colour and bones: how far each may go off counts as
                // much as the level's whole error in position (as `bake` has it for the world).
                let mut attributes = Vec::with_capacity(n * 12);
                for v in b.vertices.chunks_exact(VERTEX_BYTES) {
                    attributes.extend((0..3).map(|k| v[12 + k] as i8 as f32 / 127.0 / 0.15));
                    attributes.extend([f(v, 16) * length / error, f(v, 20) * length / error]);
                    attributes.extend((0..4).map(|k| v[24 + k] as f32 / 255.0 / 0.12));
                    attributes.extend((0..3).map(|i| (0..4).map(|k| at[v[28 + k] as usize][i] * v[32 + k] as f32 / 255.0).sum::<f32>() / 8.0 / error));
                }
                attributes
            };
            let full: Vec<u32> = b.indices.iter().map(|&i| i as u32).collect();
            let shapes = Shapes::new(&full, &positions);
            let mut from = full;
            for (l, error) in ACTOR_LOD_ERRORS.iter().enumerate().skip(1) {
                let error = &(error * if face.contains(&index) { FACE } else { 1.0 });
                let relative = error / extent;
                let less = meshopt::simplify_with_attributes_and_locks_decoder(&from, &positions, &attributes(*error), &[relative; 12], 12 * 4, &vec![false; n], 0, relative, meshopt::SimplifyOptions::None, None);
                let less = shapes.keep_whole(&from, less, &positions, *error, Shapes::SEEN);
                if less.len() * 7 <= from.len() * 6 && !less.is_empty() {
                    from = meshopt::optimize_vertex_cache(&less, n);
                    out[l - 1] = from.iter().map(|&i| i as u16).collect();
                }
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::actors::{pack_vertex, ActorBatch};

    /// A tube along z, bent by two bones at its middle.
    fn tube() -> ModelFile {
        let (around, along) = (24u16, 40u16);
        let mut vertices = Vec::new();
        for z in 0..along {
            for a in 0..around {
                let (s, c) = (a as f32 / around as f32 * std::f32::consts::TAU).sin_cos();
                let lower = if z < along / 2 { 1.0 } else { 0.0 };
                pack_vertex(&mut vertices, [c * 8.0, s * 8.0, z as f32 * 2.0], [c, s, 0.0], [0.5, 0.5], [255; 4], [0, 1, 0, 0], [lower, 1.0 - lower, 0.0, 0.0]);
            }
        }
        let mut indices = Vec::new();
        for z in 0..along - 1 {
            for a in 0..around {
                let (b, up) = ((a + 1) % around, around);
                let i = |a: u16, z: u16| z * up + a;
                indices.extend([i(a, z), i(b, z), i(a, z + 1), i(b, z), i(b, z + 1), i(a, z + 1)]);
            }
        }
        ModelFile { palette: vec![0, 1], textures: vec!["a.dds".into()], batches: vec![ActorBatch { texture: 0, alpha: 0, alpha_ref: 0, vertices, indices }], max: [8.0, 8.0, 80.0], ..Default::default() }
    }

    #[test]
    fn levels_get_shorter_and_leave_the_vertices_alone() {
        let m = tube();
        let packed = with_levels(&m.to_packed(), &[]).expect("worth it");
        let with = ModelFile::from_bytes(&packed).unwrap();
        assert_eq!(with.batches, m.batches);
        let mut before = m.batches[0].indices.len();
        for l in with.levels[0].iter().filter(|l| !l.is_empty()) {
            assert!(l.len() * 7 <= before * 6 && l.len() % 3 == 0);
            assert!(l.iter().all(|&i| (i as usize) < 24 * 40));
            before = l.len();
        }
        assert!(before * 3 < m.batches[0].indices.len(), "{before}");
        // A head keeps more of itself.
        let face = levels(&m, &[0]);
        assert!(face[0][0].len() > with.levels[0][0].len());
        assert_eq!(faces("24af528020c66e1b.nvm 4 0 27 acc7c061b66e0b21.nvf\n24af528020c66e1b.nvm 6 0 9 x.nvf\n")[&0x24af528020c66e1b], [4, 6]);
        // Made once only.
        assert!(with_levels(&packed, &[]).is_none());
    }

    #[test]
    fn see_through_and_small_batches_stay() {
        let mut m = tube();
        m.batches[0].alpha = 2;
        assert!(with_levels(&m.to_packed(), &[]).is_none());
        let mut m = tube();
        m.batches[0].indices.truncate(30);
        assert!(with_levels(&m.to_packed(), &[]).is_none());
    }
}
