// SPDX-License-Identifier: GPL-3.0-or-later
//! The PlayStation's buttons for the key hints, drawn when the interface is loaded: nothing
//! of them is cooked, and the labels are the game font's own letters.
//!
//! From NVForever (GPL-3.0-or-later), engine/nvf-play/src/pad.rs `Glyph` (PR 1876): the face
//! signs' signed distances, the labelled capsules, the soft edge with its faint halo, and the
//! label boxed down from the font. The Vita's `L`, `R`, d-pad and rear pad are of the same
//! family, from the owner's own port (`vita/nvv-game/src/pad_glyphs.rs`).

use fnv_font::{Font, Tex};

/// A button's picture: its cover alone, `w` x `h` texels.
#[derive(Clone, Debug)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub alpha: Vec<u8>,
    /// Its height in a line, in the font's sizes.
    pub share: f32,
}

/// How tall the pictures are made: about twice what a line shows them at, as the screen
/// shows them smaller and the big hints are larger.
const TALL: u32 = 48;

/// The rings' outer half height and stroke, in half the picture's height (pad.rs).
const OUTER: f32 = 0.68;
const STROKE: f32 = 0.17;
/// A capsule's corner, the room beside its label and its least width by its height (pad.rs).
const CORNER: f32 = 0.25;
const PAD_X: f32 = 9.0 / 32.0;
const LEAST_ASPECT: f32 = 1.35;
/// Room for the halo.
const HALO: f32 = 0.32;
/// Heights in a line, in font sizes (pad.rs `glyph_share`).
const FACE_SHARE: f32 = 0.85;
const LABEL_SHARE: f32 = 1.3;

type P = (f32, f32);

fn len(p: P) -> f32 {
    p.0.hypot(p.1)
}

fn rect(p: P, half: P, corner: f32) -> f32 {
    let q = (p.0.abs() - half.0 + corner, p.1.abs() - half.1 + corner);
    len((q.0.max(0.0), q.1.max(0.0))) - corner + q.0.max(q.1).min(0.0)
}

fn ring(p: P, outer: f32, stroke: f32) -> f32 {
    (len(p) - outer).max(outer - stroke - len(p))
}

fn segment(p: P, a: P, b: P) -> f32 {
    let (ab, ap) = ((b.0 - a.0, b.1 - a.1), (p.0 - a.0, p.1 - a.1));
    let t = ((ap.0 * ab.0 + ap.1 * ab.1) / (ab.0 * ab.0 + ab.1 * ab.1)).clamp(0.0, 1.0);
    len((ap.0 - ab.0 * t, ap.1 - ab.1 * t))
}

/// The share of a texel at distance `d` from the ink (pad.rs `glyph_coverage`).
fn cover(d: f32) -> f32 {
    let x = ((d + 0.02) / 0.12).clamp(0.0, 1.0);
    let halo = if d > 0.0 { 0.22 * (1.0 - d / 0.30).max(0.0) } else { 0.0 };
    (1.0 - x * x * (3.0 - 2.0 * x) + halo).clamp(0.0, 1.0)
}

/// The distance of `p` from a sign's ink, the picture from -1 to 1.
fn sign(name: &str, p: P) -> Option<f32> {
    let plus = || rect(p, (0.74, 0.29), 0.0).min(rect(p, (0.29, 0.74), 0.0));
    let pad = || plus().max(-(plus() + STROKE * 0.8));
    // The d-pad's arms a hint is about: filled.
    let arm = |x: f32, y: f32| rect((p.0.abs() - x, p.1.abs() - y), (0.22, 0.22), 0.0);
    Some(match name {
        "cross" => {
            let s = std::f32::consts::FRAC_1_SQRT_2;
            let (a, b) = ((p.0 + p.1) * s, (p.1 - p.0) * s);
            rect((a, b), (0.90, 0.09), 0.0).min(rect((b, a), (0.90, 0.09), 0.0))
        }
        "circle" => ring(p, OUTER, STROKE),
        "square" => rect(p, (0.66, 0.66), 0.04).max(-rect(p, (0.49, 0.49), 0.0)),
        "triangle" => {
            let (a, b, c) = ((0.0, -0.5625), (0.625, 0.5625), (-0.625, 0.5625));
            segment(p, a, b).min(segment(p, b, c)).min(segment(p, c, a)) - 0.085
        }
        "dpad" => pad(),
        "dpad_lr" => pad().min(arm(0.52, 0.0)),
        "dpad_ud" => pad().min(arm(0.0, 0.52)),
        "reartouch" => rect(p, (0.74, 0.52), 0.18).max(-rect(p, (0.604, 0.384), 0.044)).min(len(p) - 0.2),
        _ => return None,
    })
}

/// The picture of button `name` (`crate::ui::BUTTON_HINTS`), its label in `font`.
pub fn picture(name: &str, font: &Font, tex: &Tex) -> Option<Picture> {
    let label = match name {
        // A stick from above, with its letter, as on the pad: a dot in a ring was the same
        // picture for both ("Для движения используйте" and "Поворачивайтесь с помощью").
        "lstick" => return Some(labelled("L", font, tex, true)),
        "rstick" => return Some(labelled("R", font, tex, true)),
        "l" => "L",
        "r" => "R",
        "select" => "SELECT",
        "start" => "START",
        "lr" => {
            let (l, r) = (capsule("L", font, tex), capsule("R", font, tex));
            let w = l.w + r.w;
            let alpha = (0..TALL).flat_map(|y| [&l, &r].into_iter().flat_map(move |p| &p.alpha[(y * p.w) as usize..((y + 1) * p.w) as usize])).copied().collect();
            return Some(Picture { w, h: TALL, alpha, share: LABEL_SHARE });
        }
        _ => {
            let half = TALL as f32 * 0.5;
            let at = |v: u32| (v as f32 + 0.5) / half - 1.0;
            let mut alpha = Vec::with_capacity((TALL * TALL) as usize);
            for y in 0..TALL {
                for x in 0..TALL {
                    alpha.push((cover(sign(name, (at(x), at(y)))?) * 255.0).round() as u8);
                }
            }
            let face = matches!(name, "cross" | "circle" | "square" | "triangle");
            return Some(Picture { w: TALL, h: TALL, alpha, share: if face { FACE_SHARE } else { (FACE_SHARE + LABEL_SHARE) * 0.5 } });
        }
    };
    Some(capsule(label, font, tex))
}

/// `label` in a capsule (pad.rs `labeled_image`, `composite_label`).
fn capsule(label: &str, font: &Font, tex: &Tex) -> Picture {
    labelled(label, font, tex, false)
}

/// `label` in a capsule, or in a ring (`round`).
fn labelled(label: &str, font: &Font, tex: &Tex, round: bool) -> Picture {
    let half = TALL as f32 * 0.5;
    let glyphs: Vec<fnv_font::Glyph> = label.bytes().map(|c| *font.glyph(c)).collect();
    let drawn = || glyphs.iter().filter(|g| g.drawn());
    let rise = drawn().map(|g| g.ascent).fold(0.0, f32::max);
    let depth = drawn().map(|g| g.height - g.ascent).fold(0.0, f32::max);
    // The label about 0.45 of the picture's height, 0.4 in a ring.
    let scale = if rise + depth > 0.0 { (if round { 0.4 } else { 0.45 }) * TALL as f32 / (rise + depth) } else { 1.0 };
    let long = (glyphs.iter().map(|g| g.advance()).sum::<f32>() - glyphs.last().map_or(0.0, |g| g.after)) * scale;
    let body = (long / half * 0.5 + PAD_X + STROKE).max(OUTER * LEAST_ASPECT);
    let w = if round { TALL } else { ((body + HALO) * 2.0 * half).ceil() as u32 };
    let mid = w as f32 * 0.5;
    let mut alpha = Vec::with_capacity((w * TALL) as usize);
    for y in 0..TALL {
        for x in 0..w {
            let p = ((x as f32 + 0.5 - mid) / half, (y as f32 + 0.5) / half - 1.0);
            let d = if round {
                ring(p, OUTER + 0.06, STROKE * 0.7)
            } else {
                rect(p, (body, OUTER), CORNER).max(-rect(p, (body - STROKE, OUTER - STROKE), CORNER - STROKE))
            };
            alpha.push((cover(d) * 255.0).round() as u8);
        }
    }
    let base = half + (rise - depth) * 0.5 * scale;
    let mut pen = mid - long * 0.5;
    for g in &glyphs {
        if g.drawn() {
            let (gx, gy) = (pen + g.before * scale, base - g.ascent * scale);
            for y in gy.floor().max(0.0) as u32..((gy + g.height * scale).ceil() as u32).min(TALL) {
                for x in gx.floor().max(0.0) as u32..((gx + g.width * scale).ceil() as u32).min(w) {
                    // The part of the letter under this texel, in its own box.
                    let part = |v: u32, at: f32, size: f32| [v as f32, v as f32 + 1.0].map(|v| ((v - at) / (size * scale)).clamp(0.0, 1.0));
                    let (u, v) = (part(x, gx, g.width), part(y, gy, g.height));
                    let on = |t: f32, a: f32, b: f32, side: u32| (a + (b - a) * t) * side as f32;
                    let a = mean(
                        tex,
                        u.map(|t| on(t, g.uv[0], g.uv[2], tex.width)),
                        v.map(|t| on(t, g.uv[1], g.uv[3], tex.height)),
                    );
                    let o = &mut alpha[(y * w + x) as usize];
                    *o = (*o).max(a);
                }
            }
        }
        pen += g.advance() * scale;
    }
    Picture { w, h: TALL, alpha, share: LABEL_SHARE }
}

/// The mean cover of the font's picture from `x` to `x` and `y` to `y`, its texels weighted
/// by how much of each lies within.
fn mean(tex: &Tex, x: [f32; 2], y: [f32; 2]) -> u8 {
    let parts = |r: [f32; 2], side: u32| {
        (r[0].floor().max(0.0) as u32..(r[1].ceil() as u32).min(side)).map(move |i| (i, (r[1].min(i as f32 + 1.0) - r[0].max(i as f32)).max(0.0)))
    };
    let (mut sum, mut room) = (0.0, 0.0);
    for (ty, ky) in parts(y, tex.height) {
        for (tx, kx) in parts(x, tex.width) {
            sum += tex.rgba[((ty * tex.width + tx) * 4 + 3) as usize] as f32 * kx * ky;
            room += kx * ky;
        }
    }
    if room > 0.0 { (sum / room).round().min(255.0) as u8 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font whose every character is a full block 8 x 12.
    fn font() -> (Font, Tex) {
        let g = fnv_font::Glyph { uv: [0.0, 0.0, 0.5, 0.75], width: 8.0, height: 12.0, before: 1.0, after: 1.0, ascent: 12.0, ..Default::default() };
        (Font { size: 16.0, texture: String::new(), glyphs: vec![g; 256], extra: Default::default() }, Tex { width: 16, height: 16, rgba: vec![255; 1024] })
    }

    #[test]
    fn every_hint_has_its_picture() {
        let (f, t) = font();
        for (_, name) in crate::ui::BUTTON_HINTS {
            let p = picture(name, &f, &t).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(p.alpha.len(), (p.w * p.h) as usize, "{name}");
            let ink = p.alpha.iter().filter(|a| **a > 200).count() * 100 / p.alpha.len();
            assert!((8..60).contains(&ink), "{name}: {ink}%");
            // Nothing is cut off at the edge.
            assert!((0..p.h).all(|y| p.alpha[(y * p.w) as usize] < 90 && p.alpha[((y + 1) * p.w - 1) as usize] < 90), "{name}");
        }
        assert!(picture("other", &f, &t).is_none());
    }

    #[test]
    fn a_label_stays_in_its_capsule() {
        let (f, t) = font();
        let p = picture("select", &f, &t).unwrap();
        let row: Vec<u8> = p.alpha[(TALL / 2 * p.w) as usize..][..p.w as usize].to_vec();
        let ink = row.iter().position(|a| *a > 200).unwrap();
        // The capsule's side, its empty room, then the letters; the same from the right.
        let gap = row[ink..].iter().position(|a| *a < 40);
        assert!(gap.is_some_and(|g| g < 12), "{row:?}");
        assert!(p.w > 3 * picture("l", &f, &t).unwrap().w / 2);
    }
}
