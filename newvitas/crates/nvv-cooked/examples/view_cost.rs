// SPDX-License-Identifier: GPL-3.0-or-later
//! What views of the cooked world cost and where it goes: `view_cost <cooked dir> <views.txt>`,
//! a view a line: `go <world> x y z degrees` (the test scripts' own). Triangles by distance,
//! level and kind, then in all with other limits of the levels and of the distances.

use nvv_cooked::{Batch, CookedCell, Tier, LOD_ERRORS};

struct Limits {
    pixels: f32,
    small: f32,
    medium: f32,
    large: f32,
}

const NOW: Limits = Limits { pixels: 2.0, small: 3500.0, medium: 6300.0, large: 14000.0 };

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    let up = 272.0 / (65f32.to_radians() * 0.5).tan() * 960.0 / 544.0;
    for line in std::fs::read_to_string(&a[2]).unwrap().lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        let [x, y, z, deg] = [2, 3, 4, 5].map(|i| w[i].parse::<f32>().unwrap());
        let world = u32::from_str_radix(w[1], 16).unwrap();
        let (gx, gy) = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
        let cell = |d: &str, g| nvv_cooked::worldpak::read(&dir, &nvv_cooked::cell_path(&dir, d, world, g)).and_then(|b| CookedCell::from_bytes(&b).ok());
        let near: Vec<CookedCell> = (-1..=1).flat_map(|i| (-1..=1).map(move |j| (gx + i, gy + j))).filter_map(|g| cell(nvv_cooked::EXTERIOR_DIR, g)).collect();
        let (s, c) = deg.to_radians().sin_cos();
        let seen = |cell: &CookedCell, b: &Batch, l: &Limits| -> Option<(f32, usize)> {
            let d = [0, 1, 2].map(|k| cell.origin.get(k).copied().unwrap_or(0.0) + b.center[k] - [x, y, z + 110.0][k]);
            let (ahead, side) = (d[0] * s + d[1] * c, (d[0] * c - d[1] * s).abs());
            let half = 65f32.to_radians() * 0.5;
            let away = d.iter().map(|v| v * v).sum::<f32>().sqrt() - b.radius;
            let reach = match b.tier {
                Tier::Small => l.small,
                Tier::Medium => l.medium,
                _ => l.large,
            };
            if away >= reach || side * half.cos() - ahead * half.sin() > b.radius || ahead < -b.radius {
                return None;
            }
            Some((away, (1..4).rev().find(|&k| away >= LOD_ERRORS[k] * up / l.pixels).unwrap_or(0)))
        };
        let total = |l: &Limits| near.iter().flat_map(|c| c.batches.iter().filter_map(|b| seen(c, b, l).map(|(_, k)| b.lods[k].count / 3))).fold((0, 0), |t, n| (t.0 + n, t.1 + 1));
        let blocks = (-64..64).step_by(16).flat_map(|i| (-64..64).step_by(16).map(move |j| (i, j)));
        let (mut land, mut marks, mut bytes) = ([(0u32, 0u32); 2], [(0u32, 0u32); 2], 0);
        for g in blocks {
            let Some(c) = nvv_cooked::worldpak::read(&dir, &nvv_cooked::cell_path(&dir, nvv_cooked::DISTANT_DIR, world | nvv_cooked::HORIZON, g)).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
            bytes += c.pages.iter().map(|p| p.vertices.len() + p.indices.len() * 2).sum::<usize>();
            for b in &c.batches {
                let far = Batch { center: b.center.map(|v| v * nvv_cooked::HORIZON_SCALE), radius: b.radius * nvv_cooked::HORIZON_SCALE, ..b.clone() };
                let sum = if b.tier == Tier::Large { &mut marks } else { &mut land };
                let hidden = ((g.0 + (b.cell >> 2) as i32 * 4).div_euclid(4) - gx.div_euclid(4)).abs().max(((g.1 + (b.cell & 3) as i32 * 4).div_euclid(4) - gy.div_euclid(4)).abs()) <= 2;
                let at = seen(&c, &far, &Limits { large: 2e5, pixels: 2.5 * LOD_ERRORS[3] / nvv_cooked::HORIZON_LOD_ERRORS[3], ..NOW }).filter(|_| !hidden);
                for (e, k) in sum.iter_mut().zip([Some(0), at.map(|a| a.1)]) {
                    if let Some(k) = k {
                        *e = (e.0 + 1, e.1 + b.lods[k].count / 3);
                    }
                }
            }
        }
        println!("   horizon: {:.1} MiB, (batches, triangles) in all and in view: land {land:?}, landmarks {marks:?}", bytes as f32 / 1048576.0);
        let mut by = std::collections::BTreeMap::<String, (u32, u32, u32)>::new();
        for c in &near {
            for b in &c.batches {
                let Some((away, k)) = seen(c, b, &NOW) else { continue };
                let band = if away < 300.0 { "0 touching" } else if away < 1500.0 { "1 near" } else if away < 4000.0 { "2 middle" } else { "3 far" };
                for key in [format!("band {band}"), format!("level {k}"), format!("{:?} {:?}", b.tier, b.alpha)] {
                    let e = by.entry(key).or_default();
                    *e = (e.0 + 1, e.1 + b.lods[k].count / 3, e.2 + b.lods[0].count / 3);
                }
            }
        }
        println!("== {line}: {:?}", total(&NOW));
        // The distant squares, past the cells around: how far, and what of them is in view.
        let side = nvv_cooked::LOD_CELLS;
        let (qx, qy) = (gx.div_euclid(side) * side, gy.div_euclid(side) * side);
        for (radius, far) in [(2, 30000.0f32), (3, 45000.0), (4, 60000.0)] {
            let squares: Vec<CookedCell> = (-radius..=radius).flat_map(|i| (-radius..=radius).map(move |j| (qx + i * side, qy + j * side))).filter_map(|g| cell(nvv_cooked::DISTANT_DIR, g)).collect();
            let bytes: usize = squares.iter().flat_map(|c| &c.pages).map(|p| p.vertices.len() + p.indices.len() * 2).sum();
            let l = Limits { large: far, pixels: 2.5 * LOD_ERRORS[3] / nvv_cooked::DISTANT_LOD_ERRORS[3], ..NOW };
            let mut by = [[(0u32, 0u32); 3]; 2];
            for (b, (away, k)) in squares.iter().flat_map(|c| c.batches.iter().filter_map(|b| seen(c, b, &l).map(|s| (b, s)))) {
                let e = &mut by[(b.tier == Tier::Large) as usize][if away < 8000.0 { 0 } else if away < 20000.0 { 1 } else { 2 }];
                *e = (e.0 + 1, e.1 + b.lods[k].count / 3);
            }
            println!("   distant to {far}: {} squares, {:.1} MiB; (batches, triangles) to 8000, to 20000, past: ground {:?}, objects {:?}", squares.len(), bytes as f32 / 1048576.0, by[0], by[1]);
            let mut kinds = std::collections::BTreeMap::<(usize, bool, u8), (u32, [u32; 4])>::new();
            let mut names = std::collections::BTreeMap::<&str, [u32; 4]>::new();
            for (c, b) in squares.iter().flat_map(|c| c.batches.iter().map(move |b| (c, b))).filter(|(_, b)| b.tier == Tier::Large) {
                let e = kinds.entry((b.alpha as usize, b.two_sided, b.alpha_ref)).or_default();
                e.0 += 1;
                (0..4).for_each(|k| e.1[k] += b.lods[k].count / 3);
                let n = names.entry(c.textures.get(b.texture as usize).map_or("-", |t| t.as_str())).or_default();
                (0..4).for_each(|k| n[k] += b.lods[k].count / 3);
            }
            println!("      kinds (alpha, two-sided, ref): {kinds:?}");
            let mut names: Vec<_> = names.into_iter().collect();
            names.sort_by_key(|n| std::cmp::Reverse(n.1[0]));
            println!("      most: {:?}", &names[..names.len().min(6)]);
        }
        for (k, (n, t, whole)) in by {
            println!("   {k}: {n} batches, {}k triangles (of {}k whole)", t / 1000, whole / 1000);
        }
        for (name, l) in [
            ("3 pixels", Limits { pixels: 3.0, ..NOW }),
            ("5 pixels", Limits { pixels: 5.0, ..NOW }),
            ("small 2500, medium 4500", Limits { small: 2500.0, medium: 4500.0, ..NOW }),
            ("both, 3 pixels", Limits { small: 2500.0, medium: 4500.0, pixels: 3.0, ..NOW }),
        ] {
            println!("   with {name}: {:?}", total(&l));
        }
    }
}
