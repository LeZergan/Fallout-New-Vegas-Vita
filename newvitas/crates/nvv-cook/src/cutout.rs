//! Which triangles of an alpha-tested shape need the test at all.
//!
//! The Vita's GPU shades only what shows, except where a shader can discard: such a triangle
//! is shaded whole, and so is everything behind it. Most of a fence post or a wall with a
//! window is solid in its texture, though, and some of it is nothing at all. The cooker looks
//! at the texture under each triangle: the solid ones are drawn without the test, the clear
//! ones not at all.

use fnv_dds::{Dds, Format};

/// How one triangle looks through its texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Every texel it may show passes the test.
    Solid,
    /// No texel it may show passes.
    Clear,
    Mixed,
}

/// The alpha of level `level` of a texture, row by row, and its width and height.
pub fn alpha_of(dds: &Dds, level: usize) -> Option<(Vec<u8>, usize, usize)> {
    let (w, h) = ((dds.header.width as usize >> level).max(1), (dds.header.height as usize >> level).max(1));
    let data = *dds.levels.first()?.get(level)?;
    let mut out = vec![255u8; w * h];
    match dds.format {
        Format::Dxt1 | Format::Dxt3 | Format::Dxt5 => {
            for (b, block) in data.chunks_exact(dds.format.block_bytes()?).take(w.div_ceil(4) * h.div_ceil(4)).enumerate() {
                let (x, y) = (b % w.div_ceil(4) * 4, b / w.div_ceil(4) * 4);
                for (i, a) in fnv_dds::block_alpha(dds.format, block).iter().enumerate() {
                    if x + i % 4 < w && y + i / 4 < h {
                        out[(y + i / 4) * w + x + i % 4] = *a;
                    }
                }
            }
        }
        f => out.iter_mut().zip(fnv_dds::to_rgba8(f, data)?.chunks_exact(4)).for_each(|(o, p)| *o = p[3]),
    }
    Some((out, w, h))
}

/// The alpha reference that keeps, at the size a plant's sheet is seen at (its level of about
/// 128 texels), as much of the picture at `rect` (left, top, right, bottom) as `alpha_ref`
/// keeps of the whole one: thin blades fade out of the smaller levels. Never above
/// `alpha_ref`, nor under half of it.
pub fn kept_ref(bytes: &[u8], rect: [f32; 4], alpha_ref: u8) -> u8 {
    let Ok(dds) = Dds::parse(bytes) else { return alpha_ref };
    let level = ((dds.header.width.max(dds.header.height) / 128).max(1)).ilog2() as usize;
    let cut = |level: usize| -> Option<Vec<u8>> {
        let (a, w, h) = alpha_of(&dds, level)?;
        let (x, y) = ([rect[0], rect[2]].map(|u| (u.clamp(0.0, 1.0) * w as f32) as usize), [rect[1], rect[3]].map(|v| (v.clamp(0.0, 1.0) * h as f32) as usize));
        Some((y[0]..y[1]).flat_map(|r| a[r * w + x[0]..r * w + x[1]].iter().copied()).collect())
    };
    let (Some(whole), Some(small)) = (cut(0), cut(level)) else { return alpha_ref };
    let share = |a: &[u8], t: u8| a.iter().filter(|v| **v >= t).count() as f32 / a.len().max(1) as f32;
    let want = share(&whole, alpha_ref);
    (alpha_ref / 2..=alpha_ref).rev().find(|t| share(&small, *t) >= want).unwrap_or(alpha_ref / 2)
}

/// How much of a plant's picture at `rect` (as [`kept_ref`]) to leave off at its top (`side`:
/// 0 the left, 1 the top, 2 the right, 3 the bottom of the sheet), a share of it: sheets hold
/// plants over each other, and the pictures of the lower ones begin among the roots of the upper.
/// They stood as dark specks in the air over the grass (the user's play, 2026-12-28). It then begins
/// in the middle of what is clear between the two; 0 where nothing of another's shows.
pub fn foreign_top(bytes: &[u8], rect: [f32; 4], side: usize, alpha_ref: u8) -> f32 {
    let Some((a, w, h)) = Dds::parse(bytes).ok().and_then(|d| alpha_of(&d, 0)) else { return 0.0 };
    let span = |a: f32, b: f32, n: usize| {
        let at = |k: f32| (k.clamp(0.0, 1.0) * n as f32).round() as usize;
        at(a)..at(b)
    };
    let (xs, ys) = (span(rect[0], rect[2], w), span(rect[1], rect[3], h));
    // The lines across the plant from its top on: how many texels of each pass.
    let passes = |x: usize, y: usize| a[y * w + x] >= alpha_ref;
    let mut lines: Vec<usize> = match side % 2 {
        1 => ys.map(|y| xs.clone().filter(|&x| passes(x, y)).count()).collect(),
        _ => xs.map(|x| ys.clone().filter(|&y| passes(x, y)).count()).collect(),
    };
    if side >= 2 {
        lines.reverse();
    }
    past_the_other(&lines)
}

/// [`foreign_top`] from how many texels show in each line across the plant, from its top on.
fn past_the_other(lines: &[usize]) -> f32 {
    /// How far down the roots of the one above may reach.
    const REACH: f32 = 0.25;
    let reach = (lines.len() as f32 * REACH) as usize;
    let Some(&least) = lines[..reach].iter().min() else { return 0.0 };
    // A plant that itself reaches the edge gets no thinner below it; blades crossing a gap may.
    let first = lines[..reach].iter().position(|n| *n == least).unwrap_or(0);
    let above = lines[..first].iter().copied().max().unwrap_or(0);
    if above < 2 || above <= least * 2 {
        return 0.0;
    }
    let clear = lines[first..].iter().take_while(|n| **n == least).count();
    (first + clear / 2) as f32 / lines.len() as f32
}

/// A texture's alpha, by block of 4 x 4 texels: its lowest and highest.
pub struct Coverage {
    size: [usize; 2],
    blocks: Vec<(u8, u8)>,
}

impl Coverage {
    /// None when the file does not parse or its layout has no reader.
    pub fn of(bytes: &[u8]) -> Option<Coverage> {
        let dds = Dds::parse(bytes).ok()?;
        let (w, h) = (dds.header.width as usize, dds.header.height as usize);
        let top = *dds.levels.first()?.first()?;
        let size = [w.div_ceil(4), h.div_ceil(4)];
        let mut blocks = vec![(255u8, 0u8); size[0] * size[1]];
        match dds.format {
            _ if fnv_dds::alpha_all_opaque(bytes) == Some(true) => blocks.fill((255, 255)),
            Format::Dxt1 | Format::Dxt3 | Format::Dxt5 => {
                let mut data = top.chunks_exact(dds.format.block_bytes()?);
                for b in &mut blocks {
                    let a = fnv_dds::block_alpha(dds.format, data.next()?);
                    *b = (*a.iter().min()?, *a.iter().max()?);
                }
            }
            f => {
                let rgba = fnv_dds::to_rgba8(f, top)?;
                for (i, p) in rgba.chunks_exact(4).take(w * h).enumerate() {
                    let b = &mut blocks[i / w / 4 * size[0] + i % w / 4];
                    *b = (b.0.min(p[3]), b.1.max(p[3]));
                }
            }
        }
        Some(Coverage { size, blocks })
    }

    /// How a triangle with these texture coordinates looks when texels under `alpha_ref` are
    /// dropped. One block more than it covers is looked at on every side (filtering and the
    /// first smaller mips reach there).
    pub fn look(&self, uv: [[f32; 2]; 3], alpha_ref: u8) -> Look {
        if uv.iter().flatten().any(|v| !v.is_finite()) {
            return Look::Mixed;
        }
        let p = uv.map(|t| [t[0] * self.size[0] as f32, t[1] * self.size[1] as f32]);
        let range = |k: usize| {
            let (lo, hi) = (p[0][k].min(p[1][k]).min(p[2][k]), p[0][k].max(p[1][k]).max(p[2][k]));
            (lo.floor() as i64 - 1, hi.floor() as i64 + 1)
        };
        let (x, y) = (range(0), range(1));
        // As large as the whole texture: all of it counts.
        let whole = (x.1 - x.0 + 1) as usize >= 2 * self.size[0] && (y.1 - y.0 + 1) as usize >= 2 * self.size[1];
        let (mut solid, mut clear) = (true, true);
        let mut take = |b: (u8, u8)| {
            solid &= b.0 >= alpha_ref;
            clear &= b.1 < alpha_ref;
            solid || clear
        };
        if whole {
            self.blocks.iter().all(|b| take(*b));
        } else {
            'rows: for by in y.0..=y.1 {
                for bx in x.0..=x.1 {
                    if touches(p, [bx as f32 - 1.0, by as f32 - 1.0], 3.0) {
                        let (cx, cy) = (bx.rem_euclid(self.size[0] as i64) as usize, by.rem_euclid(self.size[1] as i64) as usize);
                        if !take(self.blocks[cy * self.size[0] + cx]) {
                            break 'rows;
                        }
                    }
                }
            }
        }
        match (solid, clear) {
            (true, false) => Look::Solid,
            (false, true) => Look::Clear,
            _ => Look::Mixed,
        }
    }
}

/// Whether triangle `p` may touch the square of `side` at `at`: no edge has the square wholly
/// on its outer side. (Their bounds overlap already.)
fn touches(p: [[f32; 2]; 3], at: [f32; 2], side: f32) -> bool {
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    if area.abs() < 1e-6 {
        return true;
    }
    (0..3).all(|i| {
        let (a, b) = (p[i], p[(i + 1) % 3]);
        // Inward normal of the edge.
        let n = [(a[1] - b[1]) * area.signum(), (b[0] - a[0]) * area.signum()];
        let far = [if n[0] > 0.0 { at[0] + side } else { at[0] }, if n[1] > 0.0 { at[1] + side } else { at[1] }];
        (far[0] - a[0]) * n[0] + (far[1] - a[1]) * n[1] >= 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plant_begins_under_the_roots_of_the_one_above_it_on_the_sheet() {
        // Roots, a gap of four, the plant: from the gap's middle on.
        assert_eq!(past_the_other(&[14, 9, 0, 0, 0, 0, 3, 8, 20, 30, 30, 30, 20, 10, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5]), 4.0 / 24.0);
        // Nothing above it, and one that reaches the edge itself and only gets wider below.
        assert_eq!(past_the_other(&[0, 0, 0, 2, 9, 20, 20, 20]), 0.0);
        assert_eq!(past_the_other(&[3, 4, 9, 20, 30, 30, 20, 10]), 0.0);
        assert_eq!(past_the_other(&[]), 0.0);
    }

    /// 64 x 64 texels, the left half solid, the right clear.
    fn half() -> Coverage {
        Coverage { size: [16, 16], blocks: (0..256).map(|i| if i % 16 < 8 { (255, 255) } else { (0, 0) }).collect() }
    }

    #[test]
    fn a_triangle_is_judged_by_the_texels_under_it() {
        let c = half();
        let at = |x: f32, y: f32, s: f32| [[x, y], [x + s, y], [x, y + s]];
        assert_eq!(c.look(at(0.15, 0.1, 0.2), 128), Look::Solid);
        assert_eq!(c.look(at(0.65, 0.1, 0.2), 128), Look::Clear);
        assert_eq!(c.look(at(0.4, 0.1, 0.2), 128), Look::Mixed);
        // Close to the border, filtering reaches over it.
        assert_eq!(c.look(at(0.3, 0.1, 0.19), 128), Look::Mixed);
        // Repeats, also backwards.
        assert_eq!(c.look(at(-2.85, 7.1, 0.2), 128), Look::Solid);
        assert_eq!(c.look(at(0.0, 0.0, 5.0), 128), Look::Mixed);
        // Its bounds reach the clear half, the triangle does not.
        assert_eq!(c.look([[0.15, 0.1], [0.15, 0.9], [0.35, 0.1]], 128), Look::Solid);
        assert_eq!(c.look([[f32::NAN, 0.0]; 3], 128), Look::Mixed);
    }

    #[test]
    fn thin_blades_are_kept_in_the_small_levels() {
        // 256 x 256 and 128 x 128 texels, BGRA: blades one texel wide, four apart, which are
        // half as opaque in the smaller level.
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        let mut put = |at: usize, v: u32| dds[at..at + 4].copy_from_slice(&v.to_le_bytes());
        for (at, v) in [(4, 124), (8, 0x2_100F), (12, 256), (16, 256), (20, 1024), (28, 2), (76, 32), (80, 0x41), (88, 32), (92, 0xFF_0000), (96, 0xFF00), (100, 0xFF), (104, 0xFF00_0000), (108, 0x40_1008)] {
            put(at, v);
        }
        dds.extend((0..256 * 256).flat_map(|i| [90, 90, 90, if i % 4 == 0 { 255 } else { 0 }]));
        dds.extend((0..128 * 128).flat_map(|i| [90, 90, 90, if i % 2 == 0 { 127 } else { 0 }]));
        assert_eq!(kept_ref(&dds, [0.0, 0.0, 1.0, 1.0], 200), 127);
        // Kept as it is where nothing is lost, and never under half.
        assert_eq!(kept_ref(&dds, [0.0, 0.0, 1.0, 1.0], 100), 100);
        assert_eq!(kept_ref(&dds, [0.0, 0.0, 1.0, 1.0], 255), 127);
        assert_eq!(kept_ref(b"no texture", [0.0; 4], 90), 90);
    }

    #[test]
    fn a_thin_triangle_still_counts_what_it_crosses() {
        assert_eq!(half().look([[0.2, 0.2], [0.8, 0.2], [0.5, 0.2]], 128), Look::Mixed);
    }
}
