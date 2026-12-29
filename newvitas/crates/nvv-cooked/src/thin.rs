// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Fences, leaves and signs far off: a picture whose thin parts fade out of its smaller levels.
//!
//! What is drawn with the alpha test shows where the alpha passes it. A smaller level holds the
//! mean of the one before, so a wire two texels wide drops under the test within a level or two:
//! of the game's 487 such pictures some 20 lose a fifth or more of what shows at 64 texels,
//! `chainlinkfence01` half and `hvhooverfence02` all of it (2026-12-26, `cutout_levels`). The alpha
//! of such a level is raised until as much of it passes as of the whole picture; a level that
//! keeps its share stays as it is, to the byte. DXT1's alpha is one bit and needs none.
//!
//! Where the clear parts of a picture are painted black, the game's own smaller levels hold the leaves mixed
//! with that black: `creosotebush2` goes from 59 of 255 to 24 by 16 texels, and the bushes of Goodsprings stood
//! in the distance as black blots full of dots (the Vita, 2026-12-28; the PC, with twice the lines, shows the
//! larger levels). The colours of such a level are made again of the whole picture's, each by how solid it is;
//! and one that has come to cover more than the whole one covers less again. Not so where the clear parts hold a
//! drawing of their own: the hall rug of Doc Mitchell's house is solid and shares its picture with a torn wallpaper
//! whose alpha is nought over the rug, and lay there without its pattern (the user, 2026-12-29).

/// The test most of the game's materials ask for.
const TEST: u8 = 128;
/// The most a level's alpha is raised by: `TEST` over this.
const LOWEST: u8 = 32;
/// A level that keeps so much of the whole one's share stays.
const KEPT: f32 = 0.9;
/// The share of the whole picture that shows, of one with clear parts.
const CUT_OUT: std::ops::RangeInclusive<f32> = 0.02..=0.97;

fn alphas(five: bool, b: &[u8]) -> [u8; 16] {
    if !five {
        return std::array::from_fn(|i| ((b[i / 2] >> (4 * (i % 2))) & 15) * 17);
    }
    let (a, c) = (b[0] as u32, b[1] as u32);
    let steps: [u32; 8] = std::array::from_fn(|k| match k as u32 {
        0 => a,
        1 => c,
        k if a > c => ((8 - k) * a + (k - 1) * c) / 7,
        6 => 0,
        7 => 255,
        k => ((6 - k) * a + (k - 1) * c) / 5,
    });
    let bits = (0..6).fold(0u64, |n, i| n | (b[2 + i] as u64) << (8 * i));
    std::array::from_fn(|i| steps[(bits >> (3 * i)) as usize & 7] as u8)
}

fn raise(five: bool, b: &mut [u8], by: f32) {
    if !five {
        for x in &mut b[..8] {
            let up = |n: u8| ((n as f32 * by).round() as u8).min(15);
            *x = up(*x & 15) | up(*x >> 4) << 4;
        }
        return;
    }
    let up = |n: u8| (n as f32 * by).round().min(255.0) as u8;
    let (a, c) = (up(b[0]), up(b[1]));
    // The order of the two says how the others are made: it stays.
    let c = if b[0] > b[1] { c.min(a.saturating_sub(1)) } else { c };
    (b[0], b[1]) = (a, c);
}

/// A level whose shown colours are off by so much of the whole one's is made again.
const OFF: f32 = 0.06;
/// A level that covers so much more than the whole one covers less again.
const GROWN: f32 = 1.12;

fn colours(b: &[u8]) -> [[f32; 3]; 16] {
    let ends = [u16::from_le_bytes([b[8], b[9]]), u16::from_le_bytes([b[10], b[11]])].map(crate::bc1::from565);
    let bits = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
    std::array::from_fn(|i| {
        let far = [0.0, 1.0, 1.0 / 3.0, 2.0 / 3.0][(bits >> (2 * i)) as usize & 3];
        std::array::from_fn(|k| ends[0][k] + (ends[1][k] - ends[0][k]) * far)
    })
}

/// A level's texels: the colour times its alpha, and the alpha.
struct Texels {
    w: usize,
    h: usize,
    of: Vec<[f32; 4]>,
}

impl Texels {
    fn read(five: bool, blocks: &[u8], w: usize, h: usize) -> Texels {
        let mut of = vec![[0.0; 4]; w * h];
        for (k, b) in blocks.chunks_exact(16).enumerate() {
            let (x, y) = (k % w.div_ceil(4) * 4, k / w.div_ceil(4) * 4);
            for (i, (c, a)) in colours(b).into_iter().zip(alphas(five, b)).enumerate() {
                if x + i % 4 < w && y + i / 4 < h {
                    let a = a as f32 / 255.0;
                    of[(y + i / 4) * w + x + i % 4] = [c[0] * a, c[1] * a, c[2] * a, a];
                }
            }
        }
        Texels { w, h, of }
    }

    fn half(&self) -> Texels {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let at = |x: usize, y: usize| self.of[y.min(self.h - 1) * self.w + x.min(self.w - 1)];
        let of = (0..w * h).map(|i| {
            let (x, y) = (i % w * 2, i / w * 2);
            let four = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
            std::array::from_fn(|k| four.iter().map(|t| t[k]).sum::<f32>() / 4.0)
        });
        Texels { w, h, of: of.collect() }
    }

    /// The colours of `blocks`, a level of this size, made again of these.
    fn paint(&self, blocks: &mut [u8]) {
        let mean = |of: &mut dyn Iterator<Item = [f32; 4]>| {
            let s = of.fold([0.0f32; 4], |s, t| std::array::from_fn(|k| s[k] + t[k]));
            (s[3] > 0.004).then(|| [s[0] / s[3], s[1] / s[3], s[2] / s[3]])
        };
        let all = mean(&mut self.of.iter().copied()).unwrap_or_default();
        for (k, b) in blocks.chunks_exact_mut(16).enumerate() {
            let (x, y) = (k % self.w.div_ceil(4) * 4, k / self.w.div_ceil(4) * 4);
            let four: [[f32; 4]; 16] = std::array::from_fn(|i| self.of[(y + i / 4).min(self.h - 1) * self.w + (x + i % 4).min(self.w - 1)]);
            // What is all clear has no colour of its own: that of what is beside it.
            let near = mean(&mut four.iter().copied()).unwrap_or(all);
            let px = four.map(|t| if t[3] > 0.02 { [t[0] / t[3], t[1] / t[3], t[2] / t[3]] } else { near });
            b[8..16].copy_from_slice(&crate::bc1::block(&px));
        }
    }
}

/// The mean colour of what passes the test, and its share.
fn shown(five: bool, blocks: &[u8], w: usize, h: usize) -> Option<([f32; 3], f32)> {
    let (mut sum, mut n) = ([0.0f32; 3], 0u32);
    for (k, b) in blocks.chunks_exact(16).enumerate() {
        let (x, y) = (k % w.div_ceil(4) * 4, k / w.div_ceil(4) * 4);
        for (i, (c, a)) in colours(b).into_iter().zip(alphas(five, b)).enumerate() {
            if a >= TEST && x + i % 4 < w && y + i / 4 < h {
                n += 1;
                (0..3).for_each(|k| sum[k] += c[k]);
            }
        }
    }
    (n > 0).then(|| (sum.map(|s| s / n as f32), n as f32 / (w * h) as f32))
}

/// The DDS file with its smaller levels as solid and as bright as the whole picture; None when there is
/// nothing to do.
pub fn keep(dds: &[u8]) -> Option<Vec<u8>> {
    let new = levels(dds, true);
    painted(new.as_deref().unwrap_or(dds), true).or(new)
}

/// As the cookers of 2026-12-28 made it: what is clear painted over, whatever is drawn there.
pub fn repainted(dds: &[u8]) -> Option<Vec<u8>> {
    let new = levels(dds, true);
    painted(new.as_deref().unwrap_or(dds), false).or(new)
}

/// As the cookers before 2026-12-28 made it: only the alpha of what thins out raised.
pub fn raised(dds: &[u8]) -> Option<Vec<u8>> {
    levels(dds, false)
}

/// How much of a picture's clear part is of about one colour where nothing is drawn there.
const BLANK: f32 = 0.5;

/// Whether the clear part of a picture is painted over with one colour (true without a clear part).
fn blank(five: bool, blocks: &[u8]) -> bool {
    let (mut many, mut all) = (vec![0u32; 4096], 0u32);
    for b in blocks.chunks_exact(16) {
        for (c, _) in colours(b).iter().zip(alphas(five, b)).filter(|(_, a)| *a < 8) {
            many[c.iter().fold(0, |n, v| n << 4 | ((v / 16.0) as usize).min(15))] += 1;
            all += 1;
        }
    }
    many.iter().max().is_none_or(|m| *m as f32 >= all as f32 * BLANK)
}

fn painted(dds: &[u8], careful: bool) -> Option<Vec<u8>> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(dds.get(i..i + 4)?.try_into().ok()?));
    let (h, w, levels) = (u32_at(12)?, u32_at(16)?, u32_at(28)?.clamp(1, 16));
    let five = match dds.get(84..88)? {
        b"DXT5" => true,
        b"DXT3" => false,
        _ => return None,
    };
    let mut out: Option<Vec<u8>> = None;
    let (mut at, mut whole, mut texels) = (128usize, None, None::<Texels>);
    for l in 0..levels {
        let (lw, lh) = ((w >> l).max(1) as usize, (h >> l).max(1) as usize);
        let size = lw.div_ceil(4).checked_mul(lh.div_ceil(4))?.checked_mul(16)?;
        let Some(blocks) = dds.get(at..at.checked_add(size)?) else { break };
        let of = shown(five, blocks, lw, lh);
        if l == 0 {
            let (colour, share) = of?;
            if !CUT_OUT.contains(&share) || (careful && !blank(five, blocks)) {
                return None;
            }
            (whole, texels) = (Some(colour), Some(Texels::read(five, blocks, lw, lh)));
        } else if let Some((was, t)) = whole.zip(texels.take()) {
            let t = t.half();
            let most = was.iter().fold(8.0f32, |m, v| m.max(*v));
            if of.is_none_or(|(of, _)| (0..3).any(|k| (of[k] - was[k]).abs() > most * OFF)) {
                t.paint(&mut out.get_or_insert_with(|| dds.to_vec())[at..at + size]);
            }
            texels = Some(t);
        }
        at += size;
    }
    out
}

fn levels(dds: &[u8], also_less: bool) -> Option<Vec<u8>> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(dds.get(i..i + 4)?.try_into().ok()?));
    if dds.get(..4)? != b"DDS " {
        return None;
    }
    let (h, w, levels) = (u32_at(12)?, u32_at(16)?, u32_at(28)?.clamp(1, 16));
    let five = match dds.get(84..88)? {
        b"DXT5" => true,
        b"DXT3" => false,
        _ => return None,
    };
    let mut out: Option<Vec<u8>> = None;
    let (mut at, mut whole) = (128usize, 0.0f32);
    for l in 0..levels {
        let (lw, lh) = ((w >> l).max(1) as usize, (h >> l).max(1) as usize);
        let size = lw.div_ceil(4).checked_mul(lh.div_ceil(4))?.checked_mul(16)?;
        // (The last levels of a file cut short stay as they are.)
        let Some(blocks) = dds.get(at..at.checked_add(size)?) else { break };
        let mut many = [0u32; 256];
        for (k, b) in blocks.chunks_exact(16).enumerate() {
            let (x, y) = (k % lw.div_ceil(4) * 4, k / lw.div_ceil(4) * 4);
            for (i, a) in alphas(five, b).into_iter().enumerate() {
                if x + i % 4 < lw && y + i / 4 < lh {
                    many[a as usize] += 1;
                }
            }
        }
        let share = |t: u8| many[t as usize..].iter().sum::<u32>() as f32 / (lw * lh) as f32;
        if l == 0 {
            whole = share(TEST);
            if !CUT_OUT.contains(&whole) {
                return None;
            }
        } else if share(TEST) < whole * KEPT {
            let off = |t: u8| (share(t) - whole).abs();
            let t = (LOWEST..TEST).rev().fold(TEST, |best, t| if off(t) < off(best) { t } else { best });
            if t < TEST {
                let new = out.get_or_insert_with(|| dds.to_vec());
                new[at..at + size].chunks_exact_mut(16).for_each(|b| raise(five, b, TEST as f32 / t as f32));
            }
        } else if also_less && share(TEST) > whole * GROWN {
            let off = |t: u8| (share(t) - whole).abs();
            let t = (TEST + 1..=250).fold(TEST, |best, t| if off(t) < off(best) { t } else { best });
            if t > TEST {
                let new = out.get_or_insert_with(|| dds.to_vec());
                // (Rounded down: what is just under the test is not to pass it.)
                new[at..at + size].chunks_exact_mut(16).for_each(|b| raise(five, b, (TEST as f32 - 0.5) / t as f32));
            }
        }
        at += size;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of 16 x 16 and 8 x 8 with a block's alpha for each level.
    fn picture(kind: &[u8; 4], a: [[u8; 8]; 2]) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..4].copy_from_slice(b"DDS ");
        for (i, v) in [(12usize, 16u32), (16, 16), (28, 2)] {
            b[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[84..88].copy_from_slice(kind);
        for (n, a) in [(16, a[0]), (4, a[1])] {
            (0..n).for_each(|_| b.extend(a.iter().chain(&[7; 8])));
        }
        b
    }

    #[test]
    fn a_wire_that_fades_is_raised_to_the_share_it_had() {
        // DXT3: a quarter of the texels solid; in the smaller level they are at 5 of 15.
        let was = picture(b"DXT3", [[0x0f, 0, 0x0f, 0, 0x0f, 0, 0x0f, 0], [0x05, 0, 0x05, 0, 0x05, 0, 0x05, 0]]);
        let new = keep(&was).unwrap();
        assert_eq!(new.len(), was.len());
        assert_eq!(new[..128 + 256], was[..128 + 256], "the whole one stays");
        let b = &new[128 + 256..][..16];
        assert_eq!((alphas(false, b).iter().filter(|a| **a >= TEST).count(), &b[8..]), (4, &[7u8; 8][..]));
        assert!(keep(&new).is_none(), "once is enough");
        // DXT5, both ways of its steps: the order of its two ends stays.
        for (ends, small) in [([255, 0], [70, 0]), ([0, 255], [0, 70]), ([255, 0], [100, 99])] {
            let bits = if ends[0] > ends[1] { [0b001_000_001u16, 0b0] } else { [0b000_001_000, 0b0] };
            let row = |e: [u8; 2]| [e[0], e[1], bits[0] as u8, (bits[0] >> 8) as u8, 0b1001_0010, 0b0100_1001, 0b0010_0100, 0b1001_0010];
            let was = picture(b"DXT5", [row(ends), row(small)]);
            if let Some(new) = keep(&was) {
                let (a, b) = (&was[128 + 256..][..2], &new[128 + 256..][..2]);
                assert_eq!(a[0] > a[1], b[0] > b[1]);
                assert!(new[384..].chunks(16).zip(was[384..].chunks(16)).all(|(n, w)| n[2..] == w[2..]), "only the two ends change");
            }
        }
    }

    /// Leaves of 60 on black: the game's smaller level holds them mixed with it.
    #[test]
    fn leaves_do_not_go_dark_with_the_black_beside_them() {
        let grey = |v: f32| [[v; 3]; 16];
        let mut leaf = grey(0.0);
        (0..16).filter(|i| i % 4 < 2).for_each(|i| leaf[i] = [60.0; 3]);
        let half = [0xff, 0, 0xff, 0, 0xff, 0, 0xff, 0];
        let mut was = picture(b"DXT3", [half, [0xff, 0, 0xff, 0, 0xff, 0, 0xff, 0]]);
        was[128..].chunks_exact_mut(16).for_each(|b| b[8..].copy_from_slice(&crate::bc1::block(&leaf)));
        was[384..].chunks_exact_mut(16).for_each(|b| b[8..].copy_from_slice(&crate::bc1::block(&grey(25.0))));
        assert!(raised(&was).is_none());
        let new = keep(&was).unwrap();
        assert_eq!(new[..384], was[..384], "the whole one stays");
        let of = |b: &[u8]| shown(false, &b[384..], 8, 8).unwrap().0[1];
        assert!(of(&was) < 30.0 && (of(&new) - 60.0).abs() < 8.0, "{} {}", of(&was), of(&new));
        assert!(new[384..].chunks(16).zip(was[384..].chunks(16)).all(|(n, w)| n[..8] == w[..8]), "the alpha stays");
        assert!(keep(&new).is_none(), "once is enough");
    }

    /// A wallpaper with holes that shares its picture with a rug, solid where the alpha is nought.
    #[test]
    fn a_drawing_in_the_clear_part_stays() {
        let half = [0xff, 0, 0xff, 0, 0xff, 0, 0xff, 0];
        let mut was = picture(b"DXT3", [half, half]);
        for (n, b) in was[128..].chunks_exact_mut(16).enumerate() {
            let px: [[f32; 3]; 16] = std::array::from_fn(|i| if i % 4 < 2 { if n < 16 { [120.0, 90.0, 60.0] } else { [60.0, 45.0, 30.0] } } else { [(n * 37 % 200) as f32 + 20.0, (i * 53 % 200) as f32, (n * 91 % 220) as f32] });
            b[8..].copy_from_slice(&crate::bc1::block(&px));
        }
        assert!(keep(&was).is_none() && repainted(&was).is_some());
    }

    #[test]
    fn what_has_grown_covers_less_again() {
        let was = picture(b"DXT3", [[0xff, 0, 0, 0, 0xff, 0, 0, 0], [0xff, 0x99, 0, 0, 0xff, 0x99, 0, 0]]);
        let new = keep(&was).unwrap();
        assert_eq!(alphas(false, &new[384..][..16]).iter().filter(|a| **a >= TEST).count(), 4);
        assert!(raised(&was).is_none());
    }

    #[test]
    fn what_keeps_its_share_and_what_is_broken_stay() {
        let solid = [0xff; 8];
        assert!(keep(&picture(b"DXT3", [solid, [0; 8]])).is_none(), "no clear part");
        let half = [0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0];
        assert!(keep(&picture(b"DXT3", [half, half])).is_none());
        assert!(keep(&picture(b"DXT1", [half, [0; 8]])).is_none());
        let p = picture(b"DXT3", [half, [0x33, 0x33, 0, 0, 0x33, 0x33, 0, 0]]);
        assert!(keep(&p).is_some());
        for n in [0, 3, 90, 127, 128, 200, p.len() - 1] {
            let _ = keep(&p[..n]);
        }
    }
}
