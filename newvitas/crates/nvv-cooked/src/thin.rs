// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Fences, leaves and signs far off: a picture whose thin parts fade out of its smaller levels.
//!
//! What is drawn with the alpha test shows where the alpha passes it. A smaller level holds the
//! mean of the one before, so a wire two texels wide drops under the test within a level or two:
//! of the game's 487 such pictures some 20 lose a fifth or more of what shows at 64 texels,
//! `chainlinkfence01` half and `hvhooverfence02` all of it (2026-12-26, `cutout_levels`). The alpha
//! of such a level is raised until as much of it passes as of the whole picture; a level that
//! keeps its share stays as it is, to the byte. Colours and sizes never change. DXT1's alpha is
//! one bit and needs none.

/// The test most of the game's materials ask for.
const TEST: u8 = 128;
/// The most a level's alpha is raised by: `TEST` over this.
const LOWEST: u8 = 32;
/// A level that keeps so much of the whole one's share stays.
const KEPT: f32 = 0.9;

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

/// The DDS file with the alpha of its thinned levels raised; None when there is nothing to do.
pub fn keep(dds: &[u8]) -> Option<Vec<u8>> {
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
            if !(0.02..=0.97).contains(&whole) {
                return None;
            }
        } else if share(TEST) < whole * KEPT {
            let off = |t: u8| (share(t) - whole).abs();
            let t = (LOWEST..TEST).rev().fold(TEST, |best, t| if off(t) < off(best) { t } else { best });
            if t < TEST {
                let new = out.get_or_insert_with(|| dds.to_vec());
                new[at..at + size].chunks_exact_mut(16).for_each(|b| raise(five, b, TEST as f32 / t as f32));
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
