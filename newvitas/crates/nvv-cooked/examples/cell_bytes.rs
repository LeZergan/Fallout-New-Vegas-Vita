// SPDX-License-Identifier: GPL-3.0-or-later
//! What cooked cells take of the GPU's memory: `cell_bytes <cooked dir> <world hex> x y [x y ...]`,
//! the vertices' and indices' bytes, and which triangles, by level and kind.
use nvv_cooked::CookedCell;
use std::collections::BTreeMap;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    let world = u32::from_str_radix(&a[2], 16).unwrap();
    for g in a[3..].chunks_exact(2) {
        let g = (g[0].parse().unwrap(), g[1].parse().unwrap());
        let Some(c) = nvv_cooked::worldpak::read(&dir, &nvv_cooked::cell_path(&dir, nvv_cooked::EXTERIOR_DIR, world, g)).and_then(|b| CookedCell::from_bytes(&b).ok()) else {
            println!("{g:?} none");
            continue;
        };
        let (v, i) = c.pages.iter().fold((0, 0), |n, p| (n.0 + p.vertices.len(), n.1 + p.indices.len() * 2));
        let mut by: BTreeMap<String, (usize, [usize; 4])> = BTreeMap::new();
        for b in &c.batches {
            let e = by.entry(format!("{:?} {:?} {}", b.tier, b.alpha, c.textures.get(b.texture as usize).map_or("-", |s| s.as_str()))).or_default();
            e.0 += 1;
            for l in 0..4 {
                e.1[l] += b.lods[l].count as usize / 3;
            }
        }
        println!("{g:?}: {} pages, vertices {:.2} MiB, indices {:.2} MiB, {} batches", c.pages.len(), v as f32 / 1048576.0, i as f32 / 1048576.0, c.batches.len());
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by_key(|x| std::cmp::Reverse(x.1 .1[0]));
        for (k, (n, l)) in by.iter().take(7) {
            println!("    {k}: {n} batches, triangles by level {l:?}");
        }
    }
}
