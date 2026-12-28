// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What the triangles of a view are: `view_what <cooked dir> <world> <x> <y> <z> <degrees> [pixels]`. The heaviest
//! textures of the nine cells about, with kind, level and how far off they are.
use nvv_cooked::{worldpak, CookedCell, Tier, LOD_ERRORS};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    let world = u32::from_str_radix(&a[2], 16).unwrap();
    let [x, y, z, deg] = [3, 4, 5, 6].map(|i| a[i].parse::<f32>().unwrap());
    let pixels: f32 = a.get(7).map_or(1.0, |p| p.parse().unwrap());
    let up = 272.0 / (65f32.to_radians() * 0.5).tan() * 960.0 / 544.0;
    let (gx, gy) = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
    let (s, c) = deg.to_radians().sin_cos();
    let mut kinds = std::collections::BTreeMap::<String, [u32; 7]>::new();
    let (mut all, mut bands) = (0u32, [0u32; 6]);
    for (i, j) in (-1..=1).flat_map(|i| (-1..=1).map(move |j| (i, j))) {
        let path = nvv_cooked::cell_path(&dir, nvv_cooked::EXTERIOR_DIR, world, (gx + i, gy + j));
        let Some(cell) = worldpak::read(&dir, &path).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
        for b in &cell.batches {
            let d: [f32; 3] = std::array::from_fn(|k| cell.origin[k] + b.center[k] - [x, y, z + 110.0][k]);
            let (ahead, side) = (d[0] * s + d[1] * c, (d[0] * c - d[1] * s).abs());
            let half = 65f32.to_radians() * 0.5;
            let away = d.iter().map(|v| v * v).sum::<f32>().sqrt() - b.radius;
            let reach = match b.tier { Tier::Small => 3500.0, Tier::Medium => 9000.0, _ => 14000.0 };
            if away >= reach || side * half.cos() - ahead * half.sin() > b.radius || ahead < -b.radius {
                continue;
            }
            let l = (1..4).rev().find(|&k| away >= LOD_ERRORS[k] * up / pixels).unwrap_or(0);
            let n = b.lods[l].count / 3;
            let name = cell.textures.get(b.texture as usize).map_or("-", |t| t.as_str());
            let e = kinds.entry(format!("{:?} {:?} two {} {}", b.tier, b.alpha, b.two_sided as u8, name)).or_default();
            (e[0], e[1], e[2 + l]) = (e[0] + n, e[1] + 1, e[2 + l] + n);
            e[6] += b.lods[0].count / 3;
            all += n;
            bands[(away.max(0.0) / 1500.0).min(5.0) as usize] += n;
        }
    }
    println!("{all} triangles; by distance (1500 units each): {bands:?}");
    let mut rows: Vec<_> = kinds.into_iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.1[0]));
    println!("triangles batches level0 level1 level2 level3 whole");
    rows.iter().take(26).for_each(|(k, n)| println!("{:7} {:5} {:7} {:7} {:7} {:7} {:7}  {k}", n[0], n[1], n[2], n[3], n[4], n[5], n[6]));
}
