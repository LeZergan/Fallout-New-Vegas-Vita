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

/// Which 4×4 blocks of a texture are anything but black, or lie beside one that is ([`REACH`]).
pub struct Lit {
    wide: usize,
    high: usize,
    blocks: Vec<u32>,
}

/// The whole number at or below `x`, which lies within a million of nothing. (`floor`, `min` and
/// `max` of a float and a 64-bit remainder are calls into a library on the Vita's processor.)
#[inline(always)]
fn floor(x: f32) -> i32 {
    // SAFETY: the callers let no other number in, nor one that is not a number.
    let i = unsafe { x.to_int_unchecked::<i32>() };
    i - i32::from(i as f32 > x)
}

/// Where in a round of `n` blocks the one at `lo` lies, and how many there are up to `hi`.
#[inline(always)]
fn round(lo: i32, hi: i32, n: usize) -> (usize, usize) {
    let first = if n.is_power_of_two() { lo as usize & (n - 1) } else { lo.rem_euclid(n as i32) as usize };
    (first, ((hi - lo) as usize + 1).min(n))
}

impl Lit {
    pub fn of(t: &GpuTexture) -> Option<Lit> {
        let (wide, high) = ((t.width as usize).div_ceil(4), (t.height as usize).div_ceil(4));
        let size = t.block_bytes();
        let mut rows = vec![0; wide * high * size];
        unswizzle_blocks(&mut rows, t.chain.get(..wide * high * size)?, wide as u32, high as u32, size);
        Some(Lit::of_rows(&rows, wide, high, size))
    }

    /// Of `wide` by `high` blocks of `size` bytes, row by row.
    fn of_rows(rows: &[u8], wide: usize, high: usize, size: usize) -> Lit {
        // Both of a block's colours black: all between them are as well.
        let mut blocks = vec![0; (wide * high).div_ceil(32)];
        for (i, _) in rows.chunks_exact(size).enumerate().filter(|(_, b)| b[size - 8..size - 4] != [0; 4]) {
            for y in [high - 1, 0, 1] {
                for x in [wide - 1, 0, 1] {
                    let at = (i / wide + y) % high * wide + (i % wide + x) % wide;
                    blocks[at / 32] |= 1 << (at % 32);
                }
            }
        }
        Lit { wide, high, blocks }
    }

    /// Of a stored texture (`gputex`).
    pub fn of_stored(bytes: &[u8]) -> Option<Lit> {
        Lit::of(&GpuTexture::parse(bytes)?)
    }

    pub fn touches(&self, uv: [[f32; 2]; 3]) -> bool {
        let [a, b, c] = uv;
        let span = |k: usize, blocks: usize| {
            let (mut lo, mut hi) = (a[k], a[k]);
            for v in [b[k], c[k]] {
                lo = if v < lo { v } else { lo };
                hi = if v > hi { v } else { hi };
            }
            // (One that is not a number is none of these.)
            ([a[k], b[k], c[k]].iter().all(|v| v.abs() < f32::MAX)).then_some([lo * blocks as f32, hi * blocks as f32])
        };
        let (Some(x), Some(y)) = (span(0, self.wide), span(1, self.high)) else { return true };
        self.within(x, y)
    }

    /// Whether a block from `x[0]` to `x[1]` across and `y[0]` to `y[1]` down, both in blocks and
    /// beyond the texture's edges as it repeats, is lit or beside a lit one.
    #[inline(always)]
    fn within(&self, x: [f32; 2], y: [f32; 2]) -> bool {
        // Laid farther than whole numbers of a float go: taken as lit.
        if !(x[0] > -1e6 && x[1] < 1e6 && y[0] > -1e6 && y[1] < 1e6) {
            return true;
        }
        let (first, wide) = round(floor(x[0]), floor(x[1]), self.wide);
        let (mut row, high) = round(floor(y[0]), floor(y[1]), self.high);
        for _ in 0..high {
            let mut at = first;
            for _ in 0..wide {
                let i = row * self.wide + at;
                if self.blocks[i / 32] >> (i % 32) & 1 != 0 {
                    return true;
                }
                at = if at + 1 == self.wide { 0 } else { at + 1 };
            }
            row = if row + 1 == self.high { 0 } else { row + 1 };
        }
        false
    }

    /// As [`Lit::touches`] of a triangle's texture places as they are stored; `scale`: the
    /// texture's blocks to one step of theirs.
    #[inline(always)]
    fn touches_stored(&self, [a, b, c]: [[i16; 2]; 3], scale: [f32; 2]) -> bool {
        let span = |k: usize| [a[k].min(b[k]).min(c[k]) as f32 * scale[k], a[k].max(b[k]).max(c[k]) as f32 * scale[k]];
        self.within(span(0), span(1))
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
    let scale = [lit.wide, lit.high].map(|n| b.uv_scale() * n as f32);
    let uv = |i: u16| places.get(i as usize).copied();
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
                [Some(p), Some(q), Some(r)] => lit.touches_stored([p, q, r], scale),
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

    /// What a triangle touches, block by block as the shader reads them.
    fn plainly(lit: &[(i64, i64)], wide: i64, high: i64, uv: [[f32; 2]; 3]) -> bool {
        let span = |k: usize, blocks: i64| {
            let lo = uv.iter().map(|p| p[k]).fold(f32::MAX, f32::min) * blocks as f32 - REACH / 4.0;
            let hi = uv.iter().map(|p| p[k]).fold(f32::MIN, f32::max) * blocks as f32 + REACH / 4.0;
            (lo.floor() as i64, hi.floor() as i64)
        };
        let (x, y) = (span(0, wide), span(1, high));
        (y.0..=y.1).any(|y| (x.0..=x.1).any(|x| lit.contains(&(x.rem_euclid(wide), y.rem_euclid(high)))))
    }

    #[test]
    fn the_quick_look_says_what_the_plain_one_does() {
        // As the sizes come, and one that is no power of two.
        for (wide, high) in [(8usize, 8usize), (16, 4), (5, 3), (1, 1), (2, 1)] {
            let (mut seed, mut both) = (7u32, [0; 2]);
            let mut next = |n: u32| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 8) % n
            };
            let bright: Vec<(i64, i64)> = (0..next(3) + 1).map(|_| (next(wide as u32) as i64, next(high as u32) as i64)).collect();
            let mut rows = vec![0u8; wide * high * 8];
            for &(x, y) in &bright {
                rows[(y as usize * wide + x as usize) * 8] = 1;
            }
            let lit = Lit::of_rows(&rows, wide, high, 8);
            for i in 0..20_000 {
                let (at, size) = ([next(60_000) as i32 - 30_000, next(60_000) as i32 - 30_000], [300, 3000, 30_000][i % 3]);
                let t = [(); 3].map(|_| at.map(|v| (v + next(size) as i32 - size as i32 / 2).clamp(-32768, 32767) as i16));
                let step = crate::UV_STEP * (1 << (i % 4)) as f32;
                let uv = t.map(|p| p.map(|v| v as f32 * step));
                let is = plainly(&bright, wide as i64, high as i64, uv);
                assert_eq!(lit.touches(uv), is, "{uv:?} of {wide} by {high}, lit {bright:?}");
                assert_eq!(lit.touches_stored(t, [wide, high].map(|n| step * n as f32)), is, "{t:?} of {wide} by {high}, lit {bright:?}");
                both[is as usize] += 1;
            }
            assert!(both[1] > 0 && (wide < 8 || both[0] > 1000), "{both:?} of {wide} by {high}");
            assert!(lit.touches([[f32::NAN, 0.0]; 3]) && lit.touches([[0.0, 1e30]; 3]));
        }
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
