// SPDX-License-Identifier: GPL-3.0-or-later
//! How often each spot of a cooked cell's ground is painted, and how much of that nobody sees: triangles of a layer
//! clear at all three corners, and whatever lies under a layer solid at all three.
//! Usage: ground_share <cooked dir> <world hex> <x0> <y0> <x1> <y1>
use nvv_cooked::{seams, CookedCell, Tier, POS_SCALE, VERTEX_BYTES};
use std::collections::HashMap;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let world = u32::from_str_radix(&a[1], 16).unwrap();
    let n = |k: usize| a[k].parse::<i32>().unwrap();
    nvv_cooked::datapack::mount(dir);
    // Area: of the ground itself, of all its layers, clear, hidden under a solid layer; and of the seams' strips.
    let mut all = [0f64; 6];
    for x in n(2)..=n(4) {
        for y in n(3)..=n(5) {
            let p = nvv_cooked::cell_path(dir, nvv_cooked::EXTERIOR_DIR, world, (x, y));
            let Some(was) = nvv_cooked::worldpak::read(dir, &p).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
            let mut c = was.clone();
            seams::add(dir, &mut c);
            let mut t = [0f64; 6];
            // By triangle: its area, and per batch laid on it (in order) whether it is solid.
            let mut on: HashMap<[[i32; 2]; 3], (f64, Vec<(bool, bool)>)> = HashMap::new();
            for (i, b) in c.batches.iter().enumerate().filter(|(_, b)| matches!(b.tier, Tier::TerrainBase | Tier::TerrainLayer)) {
                let v = &c.pages[b.page as usize];
                for tri in v.indices[b.lods[0].first as usize..][..b.lods[0].count as usize].chunks_exact(3) {
                    let at = |i: u16| {
                        let v = &v.vertices[i as usize * VERTEX_BYTES..][..VERTEX_BYTES];
                        let p = |k: usize| i16::from_le_bytes([v[k * 2], v[k * 2 + 1]]) as f32 * POS_SCALE;
                        ([p(0) + b.center[0] * 0.0, p(1)], v[VERTEX_BYTES - 1])
                    };
                    let q = [at(tri[0]), at(tri[1]), at(tri[2])];
                    let e = |k: usize| [(q[k].0[0] - q[0].0[0]) as f64, (q[k].0[1] - q[0].0[1]) as f64];
                    let area = (e(1)[0] * e(2)[1] - e(1)[1] * e(2)[0]).abs() * 0.5;
                    if i >= was.batches.len() {
                        t[4] += area;
                        continue;
                    }
                    let mut k = [0, 1, 2].map(|i| q[i].0.map(|x| x.round() as i32));
                    k.sort();
                    let base = b.tier == Tier::TerrainBase;
                    t[if base { 0 } else { 1 }] += area;
                    let e = on.entry(k).or_insert((area, Vec::new()));
                    e.1.push((base, base || q.iter().all(|v| v.1 >= 254)));
                    if !base && q.iter().all(|v| v.1 <= 1) {
                        t[2] += area;
                    }
                }
            }
            for (area, l) in on.values() {
                let top = l.iter().rposition(|x| x.1).unwrap_or(0);
                t[3] += area * top as f64;
            }
            let whole = 4096.0f64 * 4096.0;
            println!("{x},{y}: ground {:.2}, layers {:.2}, of them clear {:.2}, hidden under a solid one {:.2}, seams {:.2}", t[0] / whole, t[1] / whole, t[2] / whole, t[3] / whole, t[4] / whole);
            (0..5).for_each(|k| all[k] += t[k] / whole);
            all[5] += 1.0;
        }
    }
    println!("mean of {}: ground {:.2}, layers {:.2}, clear {:.2}, hidden {:.2}, seams {:.2}", all[5], all[0] / all[5], all[1] / all[5], all[2] / all[5], all[3] / all[5], all[4] / all[5]);
}
