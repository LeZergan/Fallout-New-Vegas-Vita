//! A small DXT1 (BC1) encoder for the textures the cooker makes itself (an NPC's face with
//! its FaceGen tint): each 4 × 4 block's colours along their main axis (the endpoints
//! where the block's colours spread most, pulled in by a sixteenth), four-colour mode,
//! each texel the nearest of the four [documented: Microsoft, "Block Compression
//! (Direct3D 10)", BC1]. Written as a DDS with every mip level (box-filtered).

pub(crate) use nvv_cooked::bc1::{block, from565, to565};

/// One level (RGBA8, top row first) as DXT1 blocks.
fn level(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w.div_ceil(4) * h.div_ceil(4) * 8);
    for by in 0..h.div_ceil(4) {
        for bx in 0..w.div_ceil(4) {
            let mut px = [[0f32; 3]; 16];
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = ((bx * 4 + i % 4).min(w - 1), (by * 4 + i / 4).min(h - 1));
                let o = (y * w + x) * 4;
                *p = [rgba[o] as f32, rgba[o + 1] as f32, rgba[o + 2] as f32];
            }
            out.extend_from_slice(&block(&px));
        }
    }
    out
}

/// Half the size, each texel the mean of its four.
fn half(rgba: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            for k in 0..4 {
                let mut s = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                    s += rgba[(sy * w + sx) * 4 + k] as u32;
                }
                out[(y * nw + x) * 4 + k] = ((s + 2) / 4) as u8;
            }
        }
    }
    (out, nw, nh)
}

/// A DDS file (DXT1, every mip level) of an RGBA8 picture `w` × `h`, top row first.
pub fn dds_dxt1(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    with_mips(rgba, w, h, half)
}

/// As [`dds_dxt1`], its mips the mean of the light rather than of the display values: what is
/// small and bright stays visible from afar.
pub fn dds_dxt1_light(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    with_mips(rgba, w, h, |rgba, w, h| {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut out = vec![255u8; nw * nh * 4];
        for (i, o) in out.iter_mut().enumerate().filter(|(i, _)| i % 4 < 3) {
            let (x, y, k) = (i / 4 % nw, i / 4 / nw, i % 4);
            let light: f32 = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().map(|(dx, dy)| {
                let at = (y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1);
                (rgba[at * 4 + k] as f32 / 255.0).powf(2.2)
            }).sum();
            *o = ((light / 4.0).powf(1.0 / 2.2) * 255.0).round() as u8;
        }
        (out, nw, nh)
    })
}

fn with_mips(rgba: &[u8], w: usize, h: usize, half: impl Fn(&[u8], usize, usize) -> (Vec<u8>, usize, usize)) -> Vec<u8> {
    let mut levels = Vec::new();
    let (mut cur, mut cw, mut ch) = (rgba.to_vec(), w, h);
    loop {
        levels.push(level(&cur, cw, ch));
        if cw == 1 && ch == 1 {
            break;
        }
        let (n, nw, nh) = half(&cur, cw, ch);
        (cur, cw, ch) = (n, nw, nh);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"DDS ");
    let mut hdr = [0u32; 31];
    hdr[0] = 124;
    // CAPS | HEIGHT | WIDTH | PIXELFORMAT | MIPMAPCOUNT | LINEARSIZE
    hdr[1] = 0x1 | 0x2 | 0x4 | 0x1000 | 0x2_0000 | 0x8_0000;
    hdr[2] = h as u32;
    hdr[3] = w as u32;
    hdr[4] = levels[0].len() as u32;
    hdr[6] = levels.len() as u32;
    // The pixel format at word 18: size, FOURCC flag, "DXT1".
    hdr[18] = 32;
    hdr[19] = 0x4;
    hdr[20] = u32::from_le_bytes(*b"DXT1");
    // TEXTURE | MIPMAP | COMPLEX
    hdr[26] = 0x1000 | 0x40_0000 | 0x8;
    for v in hdr {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for l in levels {
        out.extend_from_slice(&l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_back_close_through_the_header_and_blocks() {
        // A smooth skin-like gradient 16 × 8.
        let (w, h) = (16, 8);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                rgba[o] = 150 + (x * 5) as u8;
                rgba[o + 1] = 100 + (y * 6) as u8;
                rgba[o + 2] = 80 + (x * 2) as u8;
                rgba[o + 3] = 255;
            }
        }
        let dds = dds_dxt1(&rgba, w, h);
        let hd = fnv_dds::DdsHeader::parse(&dds).expect("header");
        assert_eq!(hd.levels(), 5, "16x8 down to 1x1");
        let f = hd.format().expect("format");
        let top = &dds[hd.data_offset()..hd.data_offset() + f.level_size(16, 8)];
        let back = fnv_dds::decode_blocks(f, 16, 8, top).expect("decode");
        let worst = rgba.iter().zip(&back).enumerate().filter(|(i, _)| i % 4 != 3).map(|(_, (a, b))| (*a as i32 - *b as i32).abs()).max().unwrap();
        assert!(worst <= 12, "worst channel error {worst}");
    }
}
