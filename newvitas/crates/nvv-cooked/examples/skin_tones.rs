// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! skin_tones <cooked dir> <model>...: each batch's mean texture colour times its vertex colour, at the
//! places its vertices show, and how high it is: a head much darker than the neck under it is a fault.
use nvv_cooked::{actors::*, gputex::GpuTexture};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    for name in &a[2..] {
        let Some(m) = nvv_cooked::texpak::read_actor_file(dir, "models", name).and_then(|b| ModelFile::from_bytes(&b).ok()) else { println!("{name}: none"); continue };
        println!("{name}");
        for b in &m.batches {
            let t = m.textures.get(b.texture as usize).cloned().unwrap_or_default();
            let tex = nvv_cooked::read_texture(dir, &t).and_then(|b| GpuTexture::parse(&b).map(|t| (t.dxt, t.rows().into_iter().map(|(w, h, b)| (w, h, b.to_vec())).collect::<Vec<_>>())));
            let (mut sum, mut col, mut z, mut n) = ([0.0f32; 3], [0.0f32; 3], 0.0f32, 0.0f32);
            for v in b.vertices.chunks_exact(VERTEX_BYTES) {
                let f = |o: usize| f32::from_le_bytes(v[o..o + 4].try_into().unwrap());
                z += f(8);
                for k in 0..3 { col[k] += v[24 + k] as f32 }
                if let Some((dxt, l)) = &tex {
                    let (w, h, rows) = &l[0];
                    let (x, y) = ((f(16).rem_euclid(1.0) * *w as f32) as usize % *w as usize, (f(20).rem_euclid(1.0) * *h as f32) as usize % *h as usize);
                    let size = if *dxt == 1 { 8 } else { 16 };
                    let at = (y / 4 * (*w as usize).div_ceil(4) + x / 4) * size + size - 8;
                    let c = [u16::from_le_bytes([rows[at], rows[at + 1]]), u16::from_le_bytes([rows[at + 2], rows[at + 3]])];
                    for c in c { for (k, x) in [(c >> 11) as f32 / 31.0, (c >> 5 & 63) as f32 / 63.0, (c & 31) as f32 / 31.0].into_iter().enumerate() { sum[k] += x * 127.5 } }
                }
                n += 1.0;
            }
            println!("  z {:6.1} alpha {:02x} skin {:?} vertex {:?} {t} {:?}", z / n, b.alpha, sum.map(|x| (x / n) as i32), col.map(|x| (x / n) as i32), tex.as_ref().map(|t| (t.1[0].0, t.1[0].1)));
        }
    }
}
