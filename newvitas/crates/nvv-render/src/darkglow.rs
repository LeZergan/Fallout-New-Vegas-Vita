// SPDX-License-Identifier: GPL-3.0-or-later
//! The parts of an added batch whose texture is black there. Added light that is nothing
//! changes no pixel (the shader takes neither fog nor the grade's offset to it), but its
//! triangles are set up all the same: 8178 of the 8210 of a Securitron's glow, half of all it is
//! drawn with. Twelve of them in view filled the Vita's parameter buffer (10.7 FPS in the
//! Lucky 38's basement, device 2026-12-26).

use nvv_cooked::actors::{ActorBatch, ModelFile, VERTEX_BYTES};
use nvv_cooked::dark::{Lit, WORTH};
/// A glow over a shape is that shape again: it takes the shape's shorter index lists as its own,
/// which the cook makes for no see-through batch. It was drawn whole over a coarser body (1440
/// triangles over 167 of a far Securitron's), and not where the body is.
pub fn share_levels(m: &mut ModelFile) {
    // Place, texture place, bones and weights: all but the colour and the way it faces.
    let same = |a: &ActorBatch, b: &ActorBatch| {
        a.indices == b.indices
            && a.vertices.len() == b.vertices.len()
            && a.vertices.chunks_exact(VERTEX_BYTES).zip(b.vertices.chunks_exact(VERTEX_BYTES)).all(|(a, b)| a[..12] == b[..12] && a[16..24] == b[16..24] && a[28..] == b[28..])
    };
    for i in 0..m.batches.len().min(m.levels.len()) {
        if !added(&m.batches[i]) || m.levels[i].iter().any(|l| !l.is_empty()) {
            continue;
        }
        let under = (0..m.levels.len().min(m.batches.len())).find(|&k| m.batches[k].alpha & 0x0F <= 1 && m.levels[k].iter().any(|l| !l.is_empty()) && same(&m.batches[i], &m.batches[k]));
        if let Some(k) = under {
            m.levels[i] = m.levels[k].clone();
        }
    }
}

/// Whether batch `b` is one worth looking through.
fn added(b: &ActorBatch) -> bool {
    b.alpha & 0x0F == 4 && b.indices.len() >= WORTH * 3
}

/// Leaves out of `m` the triangles that add black; `moves`: the batches whose texture slides or
/// is another at times. Returns how many went.
pub fn leave_out(m: &mut ModelFile, moves: impl Fn(usize) -> bool, mut texture: impl FnMut(&str) -> Option<Vec<u8>>) -> usize {
    let mut gone = 0;
    for (i, b) in m.batches.iter_mut().enumerate() {
        if !added(b) || moves(i) || m.levels.get(i).is_some_and(|l| l.iter().any(|l| !l.is_empty())) {
            continue;
        }
        let Some(bytes) = m.textures.get(b.texture as usize).and_then(|n| texture(n)) else { continue };
        let Some(lit) = Lit::of_stored(&bytes) else { continue };
        let uv = |i: u16| -> Option<[f32; 2]> {
            let v = b.vertices.get(i as usize * VERTEX_BYTES..(i as usize + 1) * VERTEX_BYTES)?;
            Some([16, 20].map(|at| f32::from_le_bytes([v[at], v[at + 1], v[at + 2], v[at + 3]])))
        };
        let left: Vec<u16> = b
            .indices
            .chunks_exact(3)
            .filter(|t| match (uv(t[0]), uv(t[1]), uv(t[2])) {
                (Some(p), Some(q), Some(r)) => lit.touches([p, q, r]),
                _ => true,
            })
            .flatten()
            .copied()
            .collect();
        // One stays, so that the batch is there as it was for whatever asks for it.
        let left = if left.is_empty() { b.indices[..3].to_vec() } else { left };
        gone += (b.indices.len() - left.len()) / 3;
        b.indices = left;
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::gputex::GpuTexture;
    use nvv_cooked::actors::pack_vertex;

    /// A square DXT1 texture as the cook stores it, black but for its largest level.
    fn stored(side: u32, rows: &[u8]) -> Vec<u8> {
        let levels = nvv_cooked::gputex::full_chain(side, side);
        let mut t = vec![0; nvv_cooked::gputex::HEADER];
        t[..4].copy_from_slice(nvv_cooked::gputex::MAGIC);
        (t[4], t[5]) = (1, levels as u8);
        t[8..10].copy_from_slice(&(side as u16).to_le_bytes());
        t[10..12].copy_from_slice(&(side as u16).to_le_bytes());
        let n = side.div_ceil(4);
        let mut first = vec![0; rows.len()];
        nvv_cooked::gputex::swizzle_blocks(&mut first, rows, n, n, 8);
        t.extend(first);
        for l in 1..levels {
            let n = (side >> l).max(1).div_ceil(4) as usize;
            t.extend(vec![0; n * n * 8]);
        }
        assert!(GpuTexture::parse(&t).is_some());
        t
    }

    /// A strip of `n` squares along u over a 32×32 texture lit in one block.
    fn strip(alpha: u8) -> (ModelFile, Vec<u8>) {
        let n = 64u16;
        let mut vertices = Vec::new();
        for x in 0..=n {
            for y in 0..2 {
                pack_vertex(&mut vertices, [x as f32, y as f32, 0.0], [0.0, 0.0, 1.0], [x as f32 / n as f32, y as f32 * 0.1 + 0.01], [255; 4], [0; 4], [1.0, 0.0, 0.0, 0.0]);
            }
        }
        let indices = (0..n).flat_map(|x| [2 * x, 2 * x + 1, 2 * x + 2, 2 * x + 1, 2 * x + 3, 2 * x + 2]).collect();
        let m = ModelFile { palette: vec![0], textures: vec!["glow".into()], batches: vec![ActorBatch { texture: 0, alpha, alpha_ref: 0, vertices, indices }], ..Default::default() };
        // The block at texels 16 to 19 of the first row.
        let mut rows = vec![0u8; 8 * 8 * 8];
        rows[4 * 8..4 * 8 + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        (m, stored(32, &rows))
    }

    #[test]
    fn only_what_adds_nothing_goes() {
        let (mut m, tex) = strip(0x14);
        let whole = m.batches[0].indices.clone();
        let gone = leave_out(&mut m, |_| false, |_| Some(tex.clone()));
        let left = &m.batches[0].indices;
        // Lit from u 0.5 to 0.625, four texels (0.125) and the block's edge around it.
        assert_eq!(gone + left.len() / 3, whole.len() / 3);
        assert!(gone > 70, "{gone}");
        for t in whole.chunks_exact(3) {
            let (lo, hi) = (t.iter().min().unwrap() / 2, t.iter().max().unwrap().div_ceil(2));
            let lit = hi as f32 / 64.0 >= 0.5 && lo as f32 / 64.0 <= 0.625;
            assert!(!lit || left.chunks_exact(3).any(|l| l == t), "{t:?} is lit");
        }
    }

    #[test]
    fn a_texture_that_moves_and_what_is_not_added_stay_whole() {
        for (alpha, moves) in [(0x14, true), (0x10, false), (0x02, false)] {
            let (mut m, tex) = strip(alpha);
            assert_eq!(leave_out(&mut m, |_| moves, |_| Some(tex.clone())), 0);
        }
    }

    #[test]
    fn a_glow_takes_the_levels_of_the_shape_under_it() {
        let (mut m, _) = strip(0x14);
        let glow = m.batches[0].clone();
        m.batches.push(ActorBatch { alpha: 0, ..glow.clone() });
        let mut other = ActorBatch { alpha: 0x14, ..glow };
        other.vertices[0] ^= 1;
        m.batches.push(other);
        let short = [vec![0, 1, 2], Vec::new(), Vec::new()];
        m.levels = vec![Default::default(), short.clone(), Default::default()];
        share_levels(&mut m);
        assert_eq!(m.levels, [short.clone(), short, Default::default()]);
    }

    #[test]
    fn a_batch_all_black_keeps_one_triangle() {
        let (mut m, mut tex) = strip(0x14);
        let at = tex.len();
        tex[nvv_cooked::gputex::HEADER..at].fill(0);
        leave_out(&mut m, |_| false, |_| Some(tex.clone()));
        assert_eq!(m.batches[0].indices.len(), 3);
    }
}
