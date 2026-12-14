// SPDX-License-Identifier: GPL-3.0-or-later
//! Actor models whole and at each level of detail, as large as they are on the Vita's screen
//! where the level is first drawn, then enlarged to one size: `people_sheet <cooked dir> <out.ppm> <model.nvm>...`.
//! A row a model: for each level the whole one, then the level.

use nvv_cooked::actors::{ModelFile, ACTOR_LOD_ERRORS, VERTEX_BYTES};

const PIXELS: f32 = 1.5;
const TALL: usize = 700;

struct Texture(Vec<(usize, usize, Vec<u8>)>);

impl Texture {
    fn read(dir: &std::path::Path, name: &str) -> Option<Texture> {
        let bytes = nvv_cooked::read_texture(dir, name)?;
        let t = nvv_cooked::gputex::GpuTexture::parse(&bytes)?;
        let f = match t.dxt {
            1 => fnv_dds::Format::Dxt1,
            3 => fnv_dds::Format::Dxt3,
            _ => fnv_dds::Format::Dxt5,
        };
        Some(Texture(t.rows().into_iter().filter_map(|(w, h, b)| Some((w as usize, h as usize, fnv_dds::decode_blocks(f, w, h, &b)?))).collect()))
    }

    fn at(&self, u: f32, v: f32, wide: f32) -> [f32; 4] {
        let (w, h, b) = self.0.iter().rev().find(|l| l.0 as f32 >= wide).unwrap_or(&self.0[0]);
        let (x, y) = ((u.rem_euclid(1.0) * *w as f32) as usize % w, (v.rem_euclid(1.0) * *h as f32) as usize % h);
        std::array::from_fn(|k| b[(y * w + x) * 4 + k] as f32 / 255.0)
    }
}

fn draw(m: &ModelFile, tex: &[Option<Texture>], level: usize, scale: f32, out: &mut [[u8; 3]], stride: usize, left: usize, wide: usize) -> usize {
    let f = |v: &[u8], at: usize| f32::from_le_bytes(v[at..at + 4].try_into().unwrap());
    let mut depth = vec![f32::MAX; wide * TALL];
    let (s, c) = 0.5f32.sin_cos();
    let middle = (m.min[2] + m.max[2]) * 0.5;
    let mut tris = 0;
    for (k, b) in m.batches.iter().enumerate() {
        if b.alpha & 0x80 != 0 || b.alpha & 0x0F > 2 {
            continue;
        }
        let list = (0..level).rev().filter_map(|l| m.levels.get(k).map(|x| &x[l])).find(|l| !l.is_empty()).unwrap_or(&b.indices);
        tris += list.len() / 3;
        let v = |i: u16| &b.vertices[i as usize * VERTEX_BYTES..(i as usize + 1) * VERTEX_BYTES];
        for t in list.chunks_exact(3) {
            let p: [([f32; 3], &[u8]); 3] = std::array::from_fn(|j| {
                let v = v(t[j]);
                let (x, y, z) = (f(v, 0), f(v, 4), f(v, 8));
                ([(x * c - y * s) * scale + wide as f32 / 2.0, (middle - z) * scale + TALL as f32 / 2.0, -(x * s + y * c)], v)
            });
            let area = (p[1].0[0] - p[0].0[0]) * (p[2].0[1] - p[0].0[1]) - (p[2].0[0] - p[0].0[0]) * (p[1].0[1] - p[0].0[1]);
            if area.abs() < 1e-6 {
                continue;
            }
            let lo: [usize; 2] = std::array::from_fn(|a| p.iter().map(|q| q.0[a]).fold(f32::MAX, f32::min).max(0.0) as usize);
            let hi: [usize; 2] = std::array::from_fn(|a| (p.iter().map(|q| q.0[a]).fold(0.0, f32::max) as usize + 1).min([wide, TALL][a]));
            for (y, x) in (lo[1]..hi[1]).flat_map(|y| (lo[0]..hi[0]).map(move |x| (y, x))) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w: [f32; 3] = std::array::from_fn(|j| {
                    let (a, b) = (p[(j + 1) % 3].0, p[(j + 2) % 3].0);
                    ((b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])) / area
                });
                if w.iter().any(|&w| w < 0.0) {
                    continue;
                }
                let mix = |g: &dyn Fn(&[u8]) -> f32| (0..3).map(|j| w[j] * g(p[j].1)).sum::<f32>();
                let z = (0..3).map(|j| w[j] * p[j].0[2]).sum::<f32>();
                if z >= depth[y * wide + x] {
                    continue;
                }
                let col = tex[b.texture as usize].as_ref().map_or([0.7, 0.7, 0.7, 1.0], |t| t.at(mix(&|v| f(v, 16)), mix(&|v| f(v, 20)), 130.0 * scale));
                if b.alpha & 0x0F != 0 && col[3] < 0.5 {
                    continue;
                }
                let n: [f32; 3] = std::array::from_fn(|k| mix(&|v| v[12 + k] as i8 as f32 / 127.0));
                let lit = 0.45 + 0.75 * (n[0] * 0.35 + n[1] * 0.75 + n[2] * 0.55).max(0.0);
                depth[y * wide + x] = z;
                out[y * stride + left + x] = std::array::from_fn(|k| (col[k].powf(0.8) * lit * 255.0).clamp(0.0, 255.0) as u8);
            }
        }
    }
    tris
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let scales: Vec<f32> = (1..4).map(|l| PIXELS / ACTOR_LOD_ERRORS[l]).collect();
    let widths: Vec<usize> = scales.iter().map(|s| (s * 90.0) as usize + 8).collect();
    let stride = widths.iter().sum::<usize>() * 2;
    let models = &a[2..];
    let mut out = vec![[70u8, 78, 88]; stride * TALL * models.len()];
    for (row, name) in models.iter().enumerate() {
        let m = ModelFile::from_bytes(&nvv_cooked::texpak::read_actor_file(dir, "models", name).expect("model")).expect("reads");
        let tex: Vec<_> = m.textures.iter().map(|t| Texture::read(dir, t)).collect();
        let (part, mut left, mut counts) = (&mut out[row * stride * TALL..(row + 1) * stride * TALL], 0, Vec::new());
        for l in 1..4 {
            for at in [0, l] {
                counts.push(draw(&m, &tex, at, scales[l - 1], part, stride, left, widths[l - 1]));
                left += widths[l - 1];
            }
        }
        println!("{name}: {counts:?}");
    }
    let mut ppm = format!("P6 {stride} {} 255\n", TALL * models.len()).into_bytes();
    ppm.extend(out.iter().flatten());
    std::fs::write(&a[1], ppm).expect("written");
}
