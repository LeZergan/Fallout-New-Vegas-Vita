// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a texture is black. Added light that is nothing changes no pixel (the shader takes
//! neither fog nor the grade's offset to it), but its triangles are set up all the same: a glow is
//! its whole shape once more. Half of what a Securitron was drawn with was that, and of the
//! control room of the Lucky 38 (19 FPS on the Vita, 2026-12-26).

use crate::gputex::{unswizzle_blocks, GpuTexture};
use crate::{AlphaKind, Batch, Page, Span, UV_AT, VERTEX_BYTES};

/// Batches with fewer triangles save too little for their texture to be looked through.
pub const WORTH: usize = 100;
/// How far beside a triangle its texture may still be read, texels: the filter's own one at the
/// third level of the mip chain.
const REACH: f32 = 4.0;

/// Which 4×4 blocks of a texture are anything but black.
pub struct Lit {
    wide: usize,
    high: usize,
    blocks: Vec<u32>,
}

impl Lit {
    pub fn of(t: &GpuTexture) -> Option<Lit> {
        let (wide, high) = ((t.width as usize).div_ceil(4), (t.height as usize).div_ceil(4));
        let size = t.block_bytes();
        let mut rows = vec![0; wide * high * size];
        unswizzle_blocks(&mut rows, t.chain.get(..wide * high * size)?, wide as u32, high as u32, size);
        // Both of a block's colours black: all between them are as well.
        let mut blocks = vec![0; (wide * high).div_ceil(32)];
        for (i, b) in rows.chunks_exact(size).enumerate() {
            blocks[i / 32] |= u32::from(b[size - 8..size - 4] != [0; 4]) << (i % 32);
        }
        Some(Lit { wide, high, blocks })
    }

    /// Of a stored texture (`gputex`).
    pub fn of_stored(bytes: &[u8]) -> Option<Lit> {
        Lit::of(&GpuTexture::parse(bytes)?)
    }

    pub fn touches(&self, uv: [[f32; 2]; 3]) -> bool {
        let span = |k: usize, blocks: usize| {
            let lo = uv.iter().map(|p| p[k]).fold(f32::MAX, f32::min) * blocks as f32 - REACH / 4.0;
            let hi = uv.iter().map(|p| p[k]).fold(f32::MIN, f32::max) * blocks as f32 + REACH / 4.0;
            // Not a number, or laid farther than whole numbers of a float go: taken as lit.
            (lo.abs() < 1e6 && hi.abs() < 1e6).then(|| (lo.floor() as i64, (hi.floor() as i64).min(lo.floor() as i64 + blocks as i64 - 1)))
        };
        let (Some(x), Some(y)) = (span(0, self.wide), span(1, self.high)) else { return true };
        (y.0..=y.1).any(|y| {
            let row = y.rem_euclid(self.high as i64) as usize * self.wide;
            (x.0..=x.1).any(|x| {
                let at = row + x.rem_euclid(self.wide as i64) as usize;
                self.blocks[at / 32] >> (at % 32) & 1 != 0
            })
        })
    }
}

/// Whether `b`, a batch of a cooked place, is a glow worth looking through.
pub fn worth(b: &Batch) -> bool {
    b.alpha == AlphaKind::Add && b.unlit && b.lods[0].count as usize >= WORTH * 3
}

/// The texture places of a page's vertices as they are stored, for [`leave_out`].
pub fn places(vertices: &[u8]) -> Vec<[i16; 2]> {
    vertices.chunks_exact(VERTEX_BYTES).map(|v| [i16::from_le_bytes([v[UV_AT], v[UV_AT + 1]]), i16::from_le_bytes([v[UV_AT + 2], v[UV_AT + 3]])]).collect()
}

/// Moves the triangles of `b` that add black out of its spans of `indices`, its page's: the new
/// spans, in place of the old ones. The rest of the page stays where it is.
pub fn leave_out(b: &Batch, lit: &Lit, places: &[[i16; 2]], indices: &mut [u16]) -> [Span; 4] {
    let scale = b.uv_scale();
    let uv = |i: u16| places.get(i as usize).map(|p| p.map(|v| v as f32 * scale));
    let mut spans = b.lods;
    for l in 0..4 {
        // A level that repeats another one was looked through with it.
        if let Some(k) = (0..l).find(|&k| b.lods[k] == b.lods[l]) {
            spans[l] = spans[k];
            continue;
        }
        let Some(list) = indices.get_mut(b.lods[l].first as usize..(b.lods[l].first + b.lods[l].count) as usize) else { continue };
        let mut kept = 0;
        for t in 0..list.len() / 3 {
            let t = [list[t * 3], list[t * 3 + 1], list[t * 3 + 2]];
            let seen = match t.map(uv) {
                [Some(p), Some(q), Some(r)] => lit.touches([p, q, r]),
                _ => true,
            };
            if seen {
                list[kept..kept + 3].copy_from_slice(&t);
                kept += 3;
            }
        }
        spans[l].count = kept as u32;
    }
    spans
}

/// [`leave_out`] for a whole place; returns how many triangles of its nearest level went.
pub fn leave_out_all(batches: &mut [Batch], textures: &[String], pages: &mut [Page], mut lit: impl FnMut(&str) -> Option<std::sync::Arc<Lit>>) -> usize {
    let mut gone = 0;
    let mut read: Option<(u16, Vec<[i16; 2]>)> = None;
    for b in batches.iter_mut().filter(|b| worth(b)) {
        let (Some(page), Some(lit)) = (pages.get_mut(b.page as usize), textures.get(b.texture as usize).and_then(|n| lit(n))) else { continue };
        if read.as_ref().is_none_or(|r| r.0 != b.page) {
            read = Some((b.page, places(&page.vertices)));
        }
        let Some((_, places)) = &read else { continue };
        let was = b.lods[0].count;
        b.lods = leave_out(b, &lit, places, &mut page.indices);
        gone += ((was - b.lods[0].count) / 3) as usize;
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pack_vertex, Tier};

    /// A 32×32 texture lit in one block, texels 16 to 19 of the first row, as the cook stores it.
    fn stored() -> Vec<u8> {
        let mut rows = vec![0u8; 8 * 8 * 8];
        rows[4 * 8..4 * 8 + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        let levels = crate::gputex::full_chain(32, 32);
        let mut t = vec![0; crate::gputex::HEADER];
        t[..4].copy_from_slice(crate::gputex::MAGIC);
        (t[4], t[5]) = (1, levels as u8);
        t[8..10].copy_from_slice(&32u16.to_le_bytes());
        t[10..12].copy_from_slice(&32u16.to_le_bytes());
        let mut first = vec![0; rows.len()];
        crate::gputex::swizzle_blocks(&mut first, &rows, 8, 8, 8);
        t.extend(first);
        for l in 1..levels {
            let n = (32u32 >> l).max(1).div_ceil(4) as usize;
            t.extend(vec![0; n * n * 8]);
        }
        t
    }

    #[test]
    fn a_places_glow_keeps_what_is_lit_at_every_level_and_the_page_its_other_batches() {
        let n = 128u16;
        let mut vertices = Vec::new();
        for x in 0..=n {
            for y in 0..2 {
                pack_vertex(&mut vertices, [x as f32, y as f32, 0.0], [0.0, 0.0, 1.0], [x as f32 / n as f32, y as f32 * 0.1 + 0.01], 1, [255; 4]);
            }
        }
        let whole: Vec<u16> = (0..n).flat_map(|x| [2 * x, 2 * x + 1, 2 * x + 2, 2 * x + 1, 2 * x + 3, 2 * x + 2]).collect();
        // Another batch's before and behind them, and a second level of every other square.
        let half: Vec<u16> = whole.chunks_exact(6).step_by(2).flatten().copied().collect();
        let mut indices = vec![7u16; 6];
        indices.extend(&whole);
        indices.extend(&half);
        indices.extend([9u16; 6]);
        let (a, b) = (Span { first: 6, count: whole.len() as u32 }, Span { first: 6 + whole.len() as u32, count: half.len() as u32 });
        let glow = Batch {
            texture: 0, alpha: AlphaKind::Add, alpha_ref: 0, tier: Tier::Large, cell: 0, two_sided: false, unlit: true, emit: 0, lies: 0, uv_exp: 1,
            center: [0.0; 3], radius: 1.0, page: 0, lods: [a, a, b, b],
        };
        let mut batches = vec![glow.clone(), Batch { unlit: false, ..glow.clone() }, Batch { alpha: AlphaKind::Opaque, ..glow }];
        let mut pages = vec![Page { vertices, indices: indices.clone() }];
        let lit = std::sync::Arc::new(Lit::of_stored(&stored()).unwrap());
        let gone = leave_out_all(&mut batches, &["glow".to_string()], &mut pages, |_| Some(lit.clone()));
        let now = &pages[0].indices;
        let seen = |s: Span| now[s.first as usize..(s.first + s.count) as usize].to_vec();
        let l = batches[0].lods;
        assert_eq!((l[0], l[2], gone), (l[1], l[3], whole.len() / 3 - l[0].count as usize / 3));
        // The texture is 8 blocks wide and lit in the fifth, and a triangle a block beside it counts:
        // squares 47 (it ends where the fourth begins) to 95 stay, 49 of the 128, of every other one 24.
        assert_eq!((gone, l[2].count), (2 * (128 - 49), 24 * 6));
        for (list, was) in [(seen(l[0]), &whole), (seen(l[2]), &half)] {
            for t in was.chunks_exact(3) {
                let (lo, hi) = (t.iter().min().unwrap() / 2, t.iter().max().unwrap().div_ceil(2));
                let is = hi as f32 / n as f32 >= 0.5 && lo as f32 / n as f32 <= 0.625;
                assert!(!is || list.chunks_exact(3).any(|l| l == t), "{t:?} is lit");
            }
        }
        assert_eq!((&now[..6], &now[now.len() - 6..]), (&[7u16; 6][..], &[9u16; 6][..]));
        // What has light of its own on it, or hides what is behind it, stays whole.
        assert!(batches[1..].iter().all(|of| of.lods == [a, a, b, b]));
    }
}
