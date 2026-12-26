// SPDX-License-Identifier: GPL-3.0-or-later
//! People as the Vita draws them at each quality of their textures (`nvv_cooked::fine`):
//! `quality_sheet <cooked dir> <out.ppm> <pixels a unit> <middle height> <model.nvm>...`. A row a model, a column a
//! step (the plain pack's, then each larger one). Filtered as the GPU does (trilinear). About 4
//! pixels a unit is a person who fills the screen's height, 12 a face in a talk.

use nvv_cooked::actors::{ModelFile, VERTEX_BYTES};

const TALL: usize = 540;
const WIDE: usize = 420;

type Level = (usize, usize, Vec<u8>);

fn read(dir: &std::path::Path, name: &str) -> Option<Vec<Level>> {
    let bytes = nvv_cooked::read_texture(dir, name)?;
    let t = nvv_cooked::gputex::GpuTexture::parse(&bytes)?;
    let f = [fnv_dds::Format::Dxt1, fnv_dds::Format::Dxt3, fnv_dds::Format::Dxt5][t.dxt as usize / 2];
    println!("  {name} {} x {} (DXT{}, {} KiB)", t.width, t.height, t.dxt, t.chain.len() / 1024);
    Some(t.rows().into_iter().filter_map(|(w, h, b)| Some((w as usize, h as usize, fnv_dds::decode_blocks(f, w, h, &b)?))).collect())
}

fn bilinear((w, h, b): &Level, u: f32, v: f32) -> [f32; 4] {
    let (x, y) = (u.rem_euclid(1.0) * *w as f32 - 0.5, v.rem_euclid(1.0) * *h as f32 - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let at = |dx: i32, dy: i32, k: usize| b[((y.floor() as i32 + dy).rem_euclid(*h as i32) as usize * w + (x.floor() as i32 + dx).rem_euclid(*w as i32) as usize) * 4 + k] as f32 / 255.0;
    std::array::from_fn(|k| (at(0, 0, k) * (1.0 - fx) + at(1, 0, k) * fx) * (1.0 - fy) + (at(0, 1, k) * (1.0 - fx) + at(1, 1, k) * fx) * fy)
}

/// `per` : how much of the texture a pixel spans (u and v).
fn sample(t: &[Level], u: f32, v: f32, per: f32) -> [f32; 4] {
    let l = (per * t[0].0.max(t[0].1) as f32).max(1e-6).log2().clamp(0.0, (t.len() - 1) as f32);
    let (a, b) = (bilinear(&t[l as usize], u, v), bilinear(&t[(l as usize + 1).min(t.len() - 1)], u, v));
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * l.fract())
}

fn draw(m: &ModelFile, tex: &[Option<Vec<Level>>], scale: f32, middle: f32, out: &mut [[u8; 3]], stride: usize, left: usize) {
    let f = |v: &[u8], at: usize| f32::from_le_bytes(v[at..at + 4].try_into().unwrap());
    let mut depth = vec![f32::MAX; WIDE * TALL];
    let (s, c) = 0.35f32.sin_cos();
    for b in m.batches.iter().filter(|b| b.alpha & 0x80 == 0 && b.alpha & 0x0F <= 2) {
        let v = |i: u16| &b.vertices[i as usize * VERTEX_BYTES..(i as usize + 1) * VERTEX_BYTES];
        for t in b.indices.chunks_exact(3) {
            let p: [([f32; 3], &[u8]); 3] = std::array::from_fn(|j| {
                let v = v(t[j]);
                let (x, y, z) = (f(v, 0), f(v, 4), f(v, 8));
                ([(x * c - y * s) * scale + WIDE as f32 / 2.0, (middle - z) * scale + TALL as f32 / 2.0, -(x * s + y * c)], v)
            });
            let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
            let side = |k: usize, i: usize| p[k].0[i] - p[0].0[i];
            let area = cross([side(1, 0), side(1, 1)], [side(2, 0), side(2, 1)]);
            if area.abs() < 1e-6 {
                continue;
            }
            let uv = |k: usize| [f(p[k].1, 16), f(p[k].1, 20)];
            let span = cross([uv(1)[0] - uv(0)[0], uv(1)[1] - uv(0)[1]], [uv(2)[0] - uv(0)[0], uv(2)[1] - uv(0)[1]]);
            let per = (span / area).abs().sqrt();
            let lo: [usize; 2] = std::array::from_fn(|a| p.iter().map(|q| q.0[a]).fold(f32::MAX, f32::min).max(0.0) as usize);
            let hi: [usize; 2] = std::array::from_fn(|a| (p.iter().map(|q| q.0[a]).fold(0.0, f32::max) as usize + 1).min([WIDE, TALL][a]));
            for (y, x) in (lo[1]..hi[1]).flat_map(|y| (lo[0]..hi[0]).map(move |x| (y, x))) {
                let at = [x as f32 + 0.5, y as f32 + 0.5];
                let w: [f32; 3] = std::array::from_fn(|j| {
                    let (a, b) = (p[(j + 1) % 3].0, p[(j + 2) % 3].0);
                    cross([b[0] - a[0], b[1] - a[1]], [at[0] - a[0], at[1] - a[1]]) / area
                });
                if w.iter().any(|&w| w < 0.0) {
                    continue;
                }
                let mix = |g: &dyn Fn(&[u8]) -> f32| (0..3).map(|j| w[j] * g(p[j].1)).sum::<f32>();
                let z = (0..3).map(|j| w[j] * p[j].0[2]).sum::<f32>();
                if z >= depth[y * WIDE + x] {
                    continue;
                }
                let col = tex[b.texture as usize].as_ref().map_or([0.7, 0.7, 0.7, 1.0], |t| sample(t, mix(&|v| f(v, 16)), mix(&|v| f(v, 20)), per));
                if b.alpha & 0x0F != 0 && col[3] < 0.5 {
                    continue;
                }
                let n: [f32; 3] = std::array::from_fn(|k| mix(&|v| v[12 + k] as i8 as f32 / 127.0));
                let lit = 0.45 + 0.75 * (n[0] * 0.35 + n[1] * 0.75 + n[2] * 0.55).max(0.0);
                depth[y * WIDE + x] = z;
                out[y * stride + left + x] = std::array::from_fn(|k| (col[k].powf(0.8) * lit * 255.0).clamp(0.0, 255.0) as u8);
            }
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let (scale, middle): (f32, f32) = (a[2].parse().expect("pixels a unit"), a[3].parse().expect("height"));
    let models = &a[4..];
    let stride = WIDE * 3;
    let mut out = vec![[70u8, 78, 88]; stride * TALL * models.len()];
    for (row, name) in models.iter().enumerate() {
        let m = ModelFile::from_bytes(&nvv_cooked::texpak::read_actor_file(dir, "models", name).expect("model")).expect("reads");
        for step in 0..3u8 {
            println!("{name} x{}", 1 << step);
            nvv_cooked::fine::want(step, 0);
            let tex: Vec<_> = m.textures.iter().map(|t| read(dir, t)).collect();
            draw(&m, &tex, scale, middle, &mut out[row * stride * TALL..], stride, step as usize * WIDE);
        }
    }
    let mut ppm = format!("P6 {stride} {} 255\n", TALL * models.len()).into_bytes();
    ppm.extend(out.iter().flatten());
    std::fs::write(&a[1], ppm).expect("picture");
}
