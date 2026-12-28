// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The colours of a DXT block, made by the cooker: a block's colours along their main axis (the ends where they
//! spread most, pulled in by a sixteenth), four-colour mode, each texel the nearest of the four [documented:
//! Microsoft, "Block Compression (Direct3D 10)", BC1].

/// RGB565 of a colour (0-255 a channel), rounded.
pub fn to565(c: [f32; 3]) -> u16 {
    let r = (c[0].clamp(0.0, 255.0) * 31.0 / 255.0).round() as u16;
    let g = (c[1].clamp(0.0, 255.0) * 63.0 / 255.0).round() as u16;
    let b = (c[2].clamp(0.0, 255.0) * 31.0 / 255.0).round() as u16;
    (r << 11) | (g << 5) | b
}

pub fn from565(v: u16) -> [f32; 3] {
    let (r, g, b) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
    [(r << 3 | r >> 2) as f32, (g << 2 | g >> 4) as f32, (b << 3 | b >> 2) as f32]
}

/// One block (16 texels, RGB) as its 8 bytes.
pub fn block(px: &[[f32; 3]; 16]) -> [u8; 8] {
    let mut mean = [0f32; 3];
    for p in px {
        for k in 0..3 {
            mean[k] += p[k] / 16.0;
        }
    }
    // The main axis: the covariance's largest eigenvector, by a few power steps.
    let mut cov = [[0f32; 3]; 3];
    for p in px {
        let d = [p[0] - mean[0], p[1] - mean[1], p[2] - mean[2]];
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    let mut axis = [1.0f32, 1.0, 1.0];
    for _ in 0..8 {
        let n = [0, 1, 2].map(|i| cov[i][0] * axis[0] + cov[i][1] * axis[1] + cov[i][2] * axis[2]);
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len < 1e-6 {
            break;
        }
        axis = n.map(|v| v / len);
    }
    let proj = |p: &[f32; 3]| (p[0] - mean[0]) * axis[0] + (p[1] - mean[1]) * axis[1] + (p[2] - mean[2]) * axis[2];
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for p in px {
        let t = proj(p);
        lo = lo.min(t);
        hi = hi.max(t);
    }
    // Pulled in a sixteenth of the range each side (the endpoints are rarely hit exactly).
    let inset = (hi - lo) / 16.0;
    let (lo, hi) = (lo + inset, hi - inset);
    let at = |t: f32| [mean[0] + axis[0] * t, mean[1] + axis[1] * t, mean[2] + axis[2] * t];
    let (mut c0, mut c1) = (to565(at(hi)), to565(at(lo)));
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        return out; // one colour: every index 0
    }
    let (a, b) = (from565(c0), from565(c1));
    let pal = [a, b, [0, 1, 2].map(|k| (2.0 * a[k] + b[k]) / 3.0), [0, 1, 2].map(|k| (a[k] + 2.0 * b[k]) / 3.0)];
    let mut idx = 0u32;
    for (i, p) in px.iter().enumerate() {
        let mut best = (f32::MAX, 0u32);
        for (j, c) in pal.iter().enumerate() {
            let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
            if d < best.0 {
                best = (d, j as u32);
            }
        }
        idx |= best.1 << (2 * i);
    }
    out[4..8].copy_from_slice(&idx.to_le_bytes());
    out
}
