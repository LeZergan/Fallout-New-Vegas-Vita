// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What stands in the topmost and lowest line of the grass's cards at each level of its sheets: `card_tops <cook> <x> <y>`
//! (the exterior cell of the Mojave there). A picture whose top line passes the test shows specks over the plant.
use fnv_dds::Format;
use nvv_cooked::{worldpak, AlphaKind, CookedCell, UV_AT, VERTEX_BYTES};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let at = [2, 3].map(|i: usize| (a[i].parse::<f32>().unwrap() / 4096.0).floor() as i32);
    nvv_cooked::datapack::mount(dir);
    // The cell of another cook, by the pictures of this one: a fourth word, its folder.
    let of = a.get(4).map_or(dir, |d| std::path::Path::new(d));
    let path = &worldpak::cell_files(of, 0xDA726, (at[0], at[1]))[0];
    let c = CookedCell::from_bytes(&worldpak::read(of, path).expect("the cell")).unwrap();
    eprintln!("{} batches, cut out {}", c.batches.len(), c.batches.iter().filter(|b| b.alpha == AlphaKind::Test).count());
    let mut seen = std::collections::BTreeMap::<(u16, u8, [i32; 4]), usize>::new();
    for b in c.batches.iter().filter(|b| b.alpha == AlphaKind::Test) {
        let p = &c.pages[b.page as usize];
        let l = b.lods[0];
        let drawn = &p.indices[l.first as usize..(l.first + l.count) as usize];
        // A card: what hangs together by its corners.
        let mut cards: std::collections::HashMap<u16, Vec<u16>> = Default::default();
        let mut of = std::collections::HashMap::<u16, u16>::new();
        for t in drawn.chunks_exact(3) {
            let mut own: Vec<u16> = t.to_vec();
            for i in t {
                if let Some(more) = of.get(i).copied().and_then(|k| cards.remove(&k)) {
                    own.extend(more);
                }
            }
            own.iter().for_each(|i| { of.insert(*i, t[0]); });
            cards.insert(t[0], own);
        }
        for q in cards.values() {
            let uv = q.iter().fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |r, &i| {
                let v = &p.vertices[i as usize * VERTEX_BYTES + UV_AT..][..4];
                let k = [0, 2].map(|k| (i16::from_le_bytes([v[k], v[k + 1]]) as f32 * b.uv_scale() * 1000.0).round() as i32);
                [r[0].min(k[0]), r[1].min(k[1]), r[2].max(k[0]), r[3].max(k[1])]
            });
            if std::env::var("ALL").is_err() && q.len() > 9 {
                continue;
            }
            *seen.entry((b.texture, b.alpha_ref, uv)).or_default() += 1;
        }
    }
    eprintln!("{} pictures, {:?}", seen.len(), seen.iter().max_by_key(|s| s.1));
    for ((t, test, uv), n) in seen.iter().filter(|(_, n)| **n >= 8) {
        let name = &c.textures[*t as usize];
        let Some(bytes) = nvv_cooked::read_texture(dir, name) else { eprintln!("no {name}"); continue };
        let Some(d) = nvv_cooked::gputex::GpuTexture::parse(&bytes) else { eprintln!("{name}: not made for the GPU"); continue };
        let kind = match d.dxt { 1 => Format::Dxt1, 3 => Format::Dxt3, _ => Format::Dxt5 };
        println!("{name} {kind:?} test {test} uv {uv:?} cards {n}");
        for (w, h, rows) in d.rows() {
            let (w, h) = (w as usize, h as usize);
            let mut v = vec![0u8; w * h];
            for (k, b) in rows.chunks_exact(d.block_bytes()).enumerate() {
                let (x, y) = (k % w.div_ceil(4) * 4, k / w.div_ceil(4) * 4);
                for (i, a) in fnv_dds::block_alpha(kind, b).iter().enumerate() {
                    if x + i % 4 < w && y + i / 4 < h {
                        v[(y + i / 4) * w + x + i % 4] = *a;
                    }
                }
            }
            // As the GPU reads it, between texels and repeated.
            let read = |x: f32, y: f32| {
                let (x, y) = (x * w as f32 - 0.5, y * h as f32 - 0.5);
                let (fx, fy) = (x - x.floor(), y - y.floor());
                let g = |i: i32, j: i32| v[(y.floor() as i32 + j).rem_euclid(h as i32) as usize * w + (x.floor() as i32 + i).rem_euclid(w as i32) as usize] as f32;
                (g(0, 0) * (1.0 - fx) + g(1, 0) * fx) * (1.0 - fy) + (g(0, 1) * (1.0 - fx) + g(1, 1) * fx) * fy
            };
            let r = uv.map(|k| k as f32 / 1000.0);
            let line = |y: f32| (0..100).filter(|i| read(r[0] + (r[2] - r[0]) * (*i as f32 + 0.5) / 100.0, y) >= *test as f32).count();
            let shares: Vec<usize> = [0.0, 0.05, 0.1, 0.2, 0.4, 0.6, 0.8, 0.95, 1.0].iter().map(|k| line(r[1] + (r[3] - r[1]) * k)).collect();
            println!("   {w}x{h}: {shares:?}");
        }
    }
}
