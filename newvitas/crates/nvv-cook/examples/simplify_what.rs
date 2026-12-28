// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What keeps a texture's batches from getting simpler: `simplify_what <cooked dir> <world> <x> <y> <texture>`. The triangles
//! left at errors of 2, 4 and 8 units (each from the one before) with the attributes weighed otherwise.
use nvv_cooked::{worldpak, CookedCell, NORMAL_AT, POS_SCALE, UV_AT, UV_STEP, VERTEX_BYTES};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let path = nvv_cooked::cell_path(dir, nvv_cooked::EXTERIOR_DIR, u32::from_str_radix(&a[2], 16).unwrap(), (a[3].parse().unwrap(), a[4].parse().unwrap()));
    let c = CookedCell::from_bytes(&worldpak::read(dir, &path).expect("cell")).unwrap();
    for b in c.batches.iter().filter(|b| c.textures.get(b.texture as usize).is_some_and(|t| t.starts_with(&a[5]))) {
        let p = &c.pages[b.page as usize];
        let old = &p.indices[b.lods[0].first as usize..][..b.lods[0].count as usize];
        let mut place = std::collections::HashMap::new();
        let mut v: Vec<&[u8]> = Vec::new();
        let first: Vec<u32> = old.iter().map(|&i| *place.entry(i).or_insert_with(|| { v.push(&p.vertices[i as usize * VERTEX_BYTES..][..VERTEX_BYTES]); v.len() as u32 - 1 })).collect();
        let short = |v: &[u8], at: usize| i16::from_le_bytes([v[at], v[at + 1]]) as f32;
        let positions: Vec<[f32; 3]> = v.iter().map(|v| std::array::from_fn(|k| short(v, k * 2) * POS_SCALE)).collect();
        let places: std::collections::HashSet<[u32; 3]> = positions.iter().map(|p| p.map(f32::to_bits)).collect();
        let extent = (0..3).map(|k| positions.iter().map(|p| p[k]).fold(f32::MIN, f32::max) - positions.iter().map(|p| p[k]).fold(f32::MAX, f32::min)).fold(1.0, f32::max);
        println!("{} triangles, {} vertices at {} places, as baked {:?}", first.len() / 3, v.len(), places.len(), b.lods.map(|l| l.count / 3));
        for (name, normal, uv, colour) in [("now", 0.35, 0.03, 0.12), ("normals x3", 1.0, 0.03, 0.12), ("uv x4", 0.35, 0.12, 0.12), ("all x4", 1.4, 0.12, 0.5), ("shape only", 1e6, 1e6, 1e6)] {
            let scale = UV_STEP * (1u32 << b.uv_exp) as f32;
            let mut attributes = Vec::new();
            for v in &v {
                let (x, y) = (v[NORMAL_AT] as i8 as f32 / 127.0, v[NORMAL_AT + 1] as i8 as f32 / 127.0);
                let z = 1.0 - x.abs() - y.abs();
                let t = (-z).max(0.0);
                let off = |v: f32| if v >= 0.0 { v - t } else { v + t };
                attributes.extend([off(x), off(y), z].map(|x| x / normal));
                attributes.extend([short(v, UV_AT) * scale / uv, short(v, UV_AT + 2) * scale / uv]);
                attributes.extend((0..4).map(|k| v[nvv_cooked::COLOR_AT + k] as f32 / 255.0 / colour));
            }
            let mut from = first.clone();
            let mut left = Vec::new();
            for error in [2.0f32, 4.0, 8.0, 16.0] {
                let r = error / extent;
                from = meshopt::simplify_with_attributes_and_locks_decoder(&from, &positions, &attributes, &[r; 9], 36, &vec![false; v.len()], 0, r, meshopt::SimplifyOptions::None, None);
                left.push(from.len() / 3);
            }
            println!("   {name}: {left:?}");
        }
        // The corners at one place as one, whatever their texture coordinates.
        let mut one = std::collections::HashMap::new();
        let welded: Vec<u32> = first.iter().map(|&i| *one.entry(positions[i as usize].map(f32::to_bits)).or_insert(i)).collect();
        for sloppy in [false, true] {
            let mut left = Vec::new();
            let mut from: Vec<u32> = welded.chunks_exact(3).filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).flatten().copied().collect();
            for error in [2.0f32, 4.0, 8.0, 16.0] {
                let r = error / extent;
                let bytes: Vec<u8> = positions.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
                let v = meshopt::VertexDataAdapter::new(&bytes, 12, 0).unwrap();
                from = if sloppy { meshopt::simplify_sloppy(&from, &v, 36, r, None) } else { meshopt::simplify(&from, &v, 36, r, meshopt::SimplifyOptions::None, None) };
                left.push(from.len() / 3);
            }
            println!("   welded{}: {left:?}", if sloppy { ", sloppy" } else { "" });
        }
        // The shapes (by corners shared) at the last level baked, by how large and of how many triangles they are.
        let mut up: Vec<usize> = (0..v.len()).collect();
        fn root(up: &mut [usize], mut i: usize) -> usize { while up[i] != i { up[i] = up[up[i]]; i = up[i]; } i }
        let mut at = std::collections::HashMap::new();
        for (i, p) in positions.iter().enumerate() { let j = *at.entry(p.map(f32::to_bits)).or_insert(i); let (a, b) = (root(&mut up, i), root(&mut up, j)); up[a] = b; }
        for t in first.chunks_exact(3) { for k in 1..3 { let (a, b) = (root(&mut up, t[0] as usize), root(&mut up, t[k] as usize)); up[a] = b; } }
        let mut shapes: std::collections::HashMap<usize, ([usize; 4], [f32; 3], [f32; 3])> = std::collections::HashMap::new();
        for l in 0..4 {
            for t in p.indices[b.lods[l].first as usize..][..b.lods[l].count as usize].chunks_exact(3) {
                let Some(ids) = t.iter().map(|i| place.get(i).copied()).collect::<Option<Vec<u32>>>() else { continue };
                let s = shapes.entry(root(&mut up, ids[0] as usize)).or_insert(([0; 4], [f32::MAX; 3], [f32::MIN; 3]));
                s.0[l] += 1;
                for i in ids { for k in 0..3 { s.1[k] = s.1[k].min(positions[i as usize][k]); s.2[k] = s.2[k].max(positions[i as usize][k]); } }
            }
        }
        let mut by = std::collections::BTreeMap::<(u32, usize), (usize, [usize; 4])>::new();
        for s in shapes.values() {
            let mut d: Vec<f32> = (0..3).map(|k| s.2[k] - s.1[k]).collect();
            d.sort_by(f32::total_cmp);
            let e = by.entry(([8.0, 16.0, 48.0, 100.0, 1e9].iter().position(|m| d[2] < *m).unwrap() as u32, [2, 6, 12, 24, 60, usize::MAX].iter().position(|m| s.0[0] <= *m).unwrap())).or_default();
            e.0 += 1;
            (0..4).for_each(|l| e.1[l] += s.0[l]);
        }
        for ((size, n), (count, t)) in by { println!("   shapes {} long, {} triangles: {count}, triangles by level {t:?}", ["<8", "<16", "<48", "<100", "100+"][size as usize], ["1-2", "3-6", "7-12", "13-24", "25-60", "61+"][n]); }
    }
}
