//! What the original's shaders add to a surface from its other textures, worked into the one
//! texture the Vita reads: the relief of the normal map and the light of the glow map. A second
//! texture and its tangents would cost the Vita's GPU a fetch for every pixel and its memory as
//! much again; this costs a frame nothing.
//!
//! The relief is an approximation [design]: PC lights a normal map by where the sun is, this by
//! a light standing a little above each texel, so that slopes darken, edges facing up catch
//! light and ones facing down are in shade, whatever the hour. Every region of the texture
//! stays as bright as it was (one texture often holds several materials, a rough brick beside
//! a flat plate).

use crate::dxt;
use fnv_dds::{Dds, Format};

/// How far the light leans towards the texture's top: an upward slope of this texture gains
/// this share of its sine.
const LEAN: f32 = 0.6;
/// Blocks changed by less than this stay as the game has them, bit for bit.
const FLAT: f32 = 0.02;
/// A texture has regions about this many times narrower than itself.
const REGION: usize = 24;
/// No texel goes darker or brighter than this.
const RANGE: (f32, f32) = (0.45, 1.6);
/// Nor one of a face than this.
const FACE: (f32, f32) = (0.74, 1.3);

/// The normal map of a diffuse texture, by the game's naming (`x.dds`, `x_n.dds`).
pub fn normal_path(path: &str) -> Option<String> {
    let stem = path.to_ascii_lowercase().strip_suffix(".dds")?.to_string();
    (!stem.ends_with("_n")).then(|| format!("{stem}_n.dds"))
}

/// The names a diffuse texture's normal map may have, the likeliest first: many of New
/// Vegas's own weapons have `x_d.dds` beside `x_n.dds` [observed: 25 of the 46 weapon
/// pictures without an `x_d_n.dds`].
pub fn normal_paths(path: &str) -> impl Iterator<Item = String> {
    let bare = path.to_ascii_lowercase().strip_suffix("_d.dds").map(|s| format!("{s}_n.dds"));
    normal_path(path).into_iter().chain(bare)
}

/// The environment mask of a diffuse texture, by the game's naming (`x.dds`, `x_m.dds`).
pub fn mask_path(path: &str) -> Option<String> {
    let stem = path.to_ascii_lowercase().strip_suffix(".dds")?.to_string();
    (!stem.ends_with("_n") && !stem.ends_with("_m")).then(|| format!("{stem}_m.dds"))
}

/// The mean of a texture's channel `c` (0..1) at a small level (64 texels wide at most).
fn channel_mean(bytes: &[u8], c: usize) -> Option<f32> {
    let dds = Dds::parse(bytes).ok()?;
    let levels = dds.levels.first()?;
    let at = (0..levels.len() as u32).find(|&l| dds.header.level_dims(l).0 <= 64).unwrap_or(levels.len() as u32 - 1);
    let (w, h) = dds.header.level_dims(at);
    let px = rgba(dds.format, w, h, levels.get(at as usize)?)?;
    let n = px.len() / 4;
    (n > 0).then(|| px.chunks_exact(4).map(|p| p[c] as f32).sum::<f32>() / n as f32 / 255.0)
}

/// How much a surface shines, as the original's lit shaders give it (0..1 each): the
/// specular strength its normal map keeps in its alpha (the mean over the texture), and the
/// share of the environment map its mask lets through. None for a texture with neither (a
/// normal map without alpha keeps 1: full).
pub fn shine(normal: Option<&[u8]>, mask: Option<&[u8]>) -> Option<(f32, f32)> {
    let spec = normal.and_then(|n| {
        let dds = Dds::parse(n).ok()?;
        if matches!(dds.format, Format::Dxt1) {
            return Some(1.0);
        }
        channel_mean(n, 3)
    });
    let env = mask.and_then(|m| channel_mean(m, 0));
    (spec.is_some() || env.is_some()).then(|| (spec.unwrap_or(0.0), env.unwrap_or(0.0)))
}

/// How much of the relief a texture gets: none where it is no lit surface, less on skin (its
/// texture is laid over the body in all directions) and on the ground (seen from above).
pub fn strength(path: &str) -> f32 {
    let p = path.to_ascii_lowercase();
    let under = |d: &str| p.contains(d);
    if [r"\interface\", r"\effects\", r"\sky\", r"\water\", r"\pipboy"].iter().any(|d| under(d)) {
        0.0
    } else if under(r"\characters\") || under(r"\landscape\") {
        0.7
    } else {
        1.0
    }
}

fn rgba(format: Format, w: u32, h: u32, data: &[u8]) -> Option<Vec<u8>> {
    match format.block_bytes() {
        Some(_) => fnv_dds::decode_blocks(format, w, h, data),
        None => fnv_dds::to_rgba8(format, data),
    }
}

/// A level of `dds` at least `w` texels wide, the smallest such (else the largest), decoded.
fn level_for(dds: &Dds, w: u32) -> Option<(Vec<u8>, usize, usize)> {
    let levels = dds.levels.first()?;
    let at = (0..levels.len() as u32).rev().find(|&l| dds.header.level_dims(l).0 >= w).unwrap_or(0);
    let (lw, lh) = dds.header.level_dims(at);
    Some((rgba(dds.format, lw, lh, levels.get(at as usize)?)?, lw as usize, lh as usize))
}

/// The night sky's star texture as it shows when added to black in linear light, as the
/// engine blends it: its alpha within its colours.
pub fn stars(bytes: &[u8]) -> Option<Vec<u8>> {
    let dds = Dds::parse(bytes).ok()?;
    let (w, h) = dds.header.level_dims(0);
    let mut px = rgba(dds.format, w, h, dds.levels.first()?.first()?)?;
    for t in px.chunks_exact_mut(4) {
        let a = (t[3] as f32 / 255.0).powf(1.0 / 2.2);
        t[..3].iter_mut().for_each(|c| *c = (*c as f32 * a).round() as u8);
        t[3] = 255;
    }
    Some(crate::dxt::dds_dxt1_light(&px, w as usize, h as usize))
}

/// How bright each texel of a `w` x `h` level is under its normal map, 1 on average around it.
fn shade(normal: &Dds, w: usize, h: usize, strength: f32) -> Option<Vec<f32>> {
    let (px, nw, nh) = level_for(normal, w as u32)?;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let o = ((y * nh / h) * nw + x * nw / w) * 4;
            let n = |k: usize| px[o + k] as f32 / 127.5 - 1.0;
            // Green points down the picture [observed: NVForever nif.md "Normal maps"].
            let (across, down) = (n(0), n(1));
            let out_of = (1.0 - across * across - down * down).max(0.0).sqrt();
            out.push(1.0 + strength * (out_of - 1.0 - LEAN * down));
        }
    }
    let around = blurred(&out, w, h, (w.max(h) / REGION).max(1));
    Some(out.iter().zip(&around).map(|(s, a)| (s / a.max(0.1)).clamp(RANGE.0, RANGE.1)).collect())
}

/// The mean of `v` (`w` x `h`, going round at its edges) within `reach` each way.
fn blurred(v: &[f32], w: usize, h: usize, reach: usize) -> Vec<f32> {
    let pass = |v: &[f32], count: usize, step: usize, lines: usize, line: usize| {
        let mut out = vec![0.0; v.len()];
        let reach = reach.min((count - 1) / 2);
        for l in 0..lines {
            let at = |i: usize| v[l * line + (i % count) * step];
            let mut sum: f32 = (0..=2 * reach).map(|i| at(i + count - reach)).sum();
            for i in 0..count {
                out[l * line + i * step] = sum / (2 * reach + 1) as f32;
                sum += at(i + reach + 1) - at(i + count - reach);
            }
        }
        out
    };
    pass(&pass(v, w, 1, h, w), h, w, w, 1)
}

/// A decoded `w` x `h` picture with the relief of `normal` (a DDS file) in its colours: a face
/// painted from its race's, before it is stored. False, and as it was, when that cannot be read.
///
/// Held to [`FACE`]: where a head's normal map folds over at its seams a texel could go nearly
/// black, a spot under each ear.
pub fn raise(rgba: &mut [u8], w: usize, h: usize, normal: &[u8], strength: f32) -> bool {
    let Some(shade) = Dds::parse(normal).ok().filter(|n| strength > 0.0 && !n.header.is_cubemap()).and_then(|n| shade(&n, w, h, strength)) else { return false };
    for (t, s) in rgba.chunks_exact_mut(4).zip(shade) {
        t[..3].iter_mut().for_each(|c| *c = (*c as f32 * s.clamp(FACE.0, FACE.1)).round().min(255.0) as u8);
    }
    true
}

/// `diffuse` (a DDS file) with the relief of `normal` (another) in its colours; its size,
/// format, levels and alpha as they were. None when one of them is of a kind not handled.
pub fn with_relief(diffuse: &[u8], normal: &[u8], strength: f32) -> Option<Vec<u8>> {
    if strength <= 0.0 {
        return None;
    }
    let (dds, bump) = (Dds::parse(diffuse).ok()?, Dds::parse(normal).ok()?);
    let kept = match dds.format {
        Format::Dxt1 => 0,
        Format::Dxt3 | Format::Dxt5 => 8,
        _ => return None,
    };
    if dds.header.is_cubemap() || bump.header.is_cubemap() {
        return None;
    }
    let mut out = diffuse.to_vec();
    let mut at = dds.header.data_offset();
    for l in 0..dds.levels.first()?.len() as u32 {
        let (w, h) = dds.header.level_dims(l);
        let size = dds.format.level_size(w, h);
        let data = diffuse.get(at..at + size)?;
        let (wu, hu) = (w as usize, h as usize);
        let shade = shade(&bump, wu, hu, strength)?;
        let px = fnv_dds::decode_blocks(dds.format, w, h, data)?;
        let step = kept + 8;
        for (i, b) in out[at..at + size].chunks_exact_mut(step).enumerate() {
            let (bx, by) = (i % wu.div_ceil(4) * 4, i / wu.div_ceil(4) * 4);
            let texel: [usize; 16] = std::array::from_fn(|k| (by + k / 4).min(hu - 1) * wu + (bx + k % 4).min(wu - 1));
            if texel.iter().all(|&t| (shade[t] - 1.0).abs() < FLAT) {
                continue;
            }
            let colour = &mut b[kept..];
            let ends = [u16::from_le_bytes([colour[0], colour[1]]), u16::from_le_bytes([colour[2], colour[3]])];
            if kept == 0 && ends[0] <= ends[1] {
                // Three colours and holes: the holes stay where they are, the colours are
                // scaled as one.
                let k = texel.iter().map(|&t| shade[t]).sum::<f32>() / 16.0;
                let new = ends.map(|c| dxt::to565(dxt::from565(c).map(|v| v * k)));
                if new[0] <= new[1] {
                    colour[0..2].copy_from_slice(&new[0].to_le_bytes());
                    colour[2..4].copy_from_slice(&new[1].to_le_bytes());
                }
                continue;
            }
            colour.copy_from_slice(&dxt::block(&texel.map(|t| std::array::from_fn(|k| (px[t * 4 + k] as f32 * shade[t]).min(255.0)))));
        }
        at += size;
    }
    Some(out)
}

/// The light a surface gives off by itself, as a texture to be added to it: its emissive
/// colour (times its multiplier) by the glow map by its own texture [NVForever nif.md
/// "Emissive light", a hypothesis there], black where an alpha test of `alpha_ref` cuts the
/// surface away. None when nothing of it would show.
pub fn glow(diffuse: &[u8], map: Option<&[u8]>, colour: [f32; 3], alpha_ref: Option<u8>) -> Option<Vec<u8>> {
    let dds = Dds::parse(diffuse).ok()?;
    let map = match map {
        Some(b) => Some(Dds::parse(b).ok()?),
        None => None,
    };
    if dds.header.is_cubemap() {
        return None;
    }
    let side = |d: &Dds| d.header.level_dims(0).0;
    let (mut px, w, h) = level_for(&dds, side(&dds).max(map.as_ref().map_or(0, side)).min(512))?;
    let lit = match &map {
        Some(m) => Some(level_for(m, w as u32)?),
        None => None,
    };
    let mut most = 0;
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 4;
            let shown = alpha_ref.is_none_or(|r| px[o + 3] >= r);
            for k in 0..3 {
                let m = lit.as_ref().map_or(255, |(m, mw, mh)| m[((y * mh / h) * mw + x * mw / w) * 4 + k]) as f32 / 255.0;
                px[o + k] = if shown { (px[o + k] as f32 * m * colour[k]).clamp(0.0, 255.0) as u8 } else { 0 };
                most = most.max(px[o + k]);
            }
        }
    }
    (most >= 16).then(|| dxt::dds_dxt1(&px, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        let px: Vec<u8> = (0..w * h).flat_map(|i| { let c = f(i % w, i / w); [c[0], c[1], c[2], 255] }).collect();
        dxt::dds_dxt1(&px, w, h)
    }

    fn top(dds: &[u8]) -> Vec<u8> {
        let d = Dds::parse(dds).unwrap();
        rgba(d.format, d.header.width, d.header.height, d.levels[0][0]).unwrap()
    }

    #[test]
    fn a_flat_normal_map_changes_nothing() {
        let d = picture(16, 16, |x, y| [(x * 9) as u8 + 60, 90, (y * 7) as u8 + 40]);
        assert_eq!(with_relief(&d, &picture(16, 16, |_, _| [128, 128, 255]), 1.0).unwrap(), d);
    }

    #[test]
    fn what_faces_up_is_brighter_and_the_whole_as_bright_as_before() {
        // Ledges: of every eight rows four lean up, four down the picture.
        let d = picture(64, 64, |_, _| [120, 120, 120]);
        let n = picture(64, 64, |_, y| if y % 8 < 4 { [128, 64, 238] } else { [128, 192, 238] });
        let px = top(&with_relief(&d, &n, 1.0).unwrap());
        let (up, down) = (px[33 * 64 * 4] as i32, px[38 * 64 * 4] as i32);
        assert!(up > down + 25, "{up} {down}");
        let mean = px.chunks(4).map(|p| p[0] as i32).sum::<i32>() / 4096;
        assert!((mean - 120).abs() <= 4, "{mean}");
    }

    #[test]
    fn a_rough_region_stays_as_bright_as_a_flat_one_beside_it() {
        let d = picture(128, 128, |_, _| [120, 120, 120]);
        // The left half is all steep sides, the right half flat.
        let n = picture(128, 128, |x, _| if x >= 64 { [128, 128, 255] } else if x % 8 < 4 { [30, 128, 200] } else { [226, 128, 200] });
        let px = top(&with_relief(&d, &n, 1.0).unwrap());
        let mean = |from: usize| (0..128 * 32).map(|i| px[(i / 32 * 128 + from + i % 32) * 4] as i32).sum::<i32>() / (128 * 32);
        assert!((mean(16) - mean(80)).abs() <= 6, "{} {}", mean(16), mean(80));
    }

    #[test]
    fn a_face_gets_its_folds_and_no_black_spots() {
        let flat: Vec<u8> = [120, 100, 80, 200].repeat(64 * 64);
        let n = picture(64, 64, |_, y| if y % 8 < 4 { [128, 10, 140] } else { [128, 245, 140] });
        let mut px = flat.clone();
        assert!(raise(&mut px, 64, 64, &n, 0.7));
        let (lo, hi) = px.chunks(4).fold((255, 0), |(l, h), p| (p[0].min(l), p[0].max(h)));
        assert!(lo >= 88 && hi > 125 && px.chunks(4).all(|p| p[3] == 200), "{lo} {hi}");
        let mut px = flat.clone();
        assert!(!raise(&mut px, 64, 64, b"not a picture", 0.7) && px == flat);
    }

    #[test]
    fn holes_stay_where_they_are() {
        // One DXT1 block of three colours and a hole in each row.
        let mut d = picture(4, 4, |_, _| [100; 3]);
        let at = Dds::parse(&d).unwrap().header.data_offset();
        d[at..at + 8].copy_from_slice(&[0x10, 0x42, 0x18, 0x63, 0xC4, 0xC4, 0xC4, 0xC4]);
        let n = picture(4, 4, |_, y| if y < 2 { [128, 64, 238] } else { [128, 192, 238] });
        let holes = |b: &[u8]| fnv_dds::block_alpha(Format::Dxt1, &b[at..at + 8]);
        assert_eq!(holes(&with_relief(&d, &n, 1.0).unwrap()), holes(&d));
    }

    #[test]
    fn only_what_the_glow_map_lights_glows() {
        let d = picture(8, 8, |_, _| [200, 100, 50]);
        let g = picture(8, 8, |x, _| if x < 4 { [255; 3] } else { [0; 3] });
        let px = top(&glow(&d, Some(&g), [1.0; 3], None).unwrap());
        assert!(px[0] > 180 && px[7 * 4] < 8);
        assert!(glow(&d, Some(&picture(8, 8, |_, _| [0; 3])), [1.0; 3], None).is_none());
    }

    #[test]
    fn which_textures_have_relief() {
        assert_eq!(normal_path(r"textures\a\B.dds").as_deref(), Some(r"textures\a\b_n.dds"));
        assert_eq!(normal_path(r"textures\a\b_n.dds"), None);
        assert_eq!(normal_paths(r"textures\a\B_d.dds").collect::<Vec<_>>(), [r"textures\a\b_d_n.dds", r"textures\a\b_n.dds"]);
        assert_eq!(normal_paths(r"textures\a\b_n.dds").count(), 0);
        assert_eq!(strength(r"textures\interface\x.dds"), 0.0);
        assert_eq!(strength(r"textures\architecture\x.dds"), 1.0);
    }
}
