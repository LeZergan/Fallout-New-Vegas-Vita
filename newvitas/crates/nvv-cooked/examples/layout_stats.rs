//! What the cooked cells ask of the GPU: `layout_stats <cooked dir> [world hex]` prints the
//! batches, vertices and, for views from the middle of many places, the draw calls as baked
//! and with neighbouring ranges of one look drawn together.
use nvv_cooked::{AlphaKind, CookedCell, Tier};
use std::collections::{BTreeMap, HashMap, HashSet};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    let world = a.get(2).and_then(|s| u32::from_str_radix(s, 16).ok()).unwrap_or(0x000D_A726);
    let (far, small) = (9000.0f32, 2200.0f32);
    let mut cells: HashMap<(i32, i32), CookedCell> = HashMap::new();
    for x in -34..34 {
        for y in -34..34 {
            let p = nvv_cooked::cell_path(&dir, nvv_cooked::EXTERIOR_DIR, world, (x, y));
            if let Some(c) = nvv_cooked::worldpak::read(&dir, &p).and_then(|b| CookedCell::from_bytes(&b).ok()) {
                cells.insert((x, y), c);
            }
        }
    }
    let sum = |f: &dyn Fn(&CookedCell) -> usize| cells.values().map(f).sum::<usize>();
    let batches = sum(&|c| c.batches.len());
    let looks = sum(&|c| c.batches.iter().map(|b| (b.texture, b.alpha, b.alpha_ref, b.tier)).collect::<HashSet<_>>().len());
    let vertices = sum(&|c| c.pages.iter().map(|p| p.vertex_count()).sum());
    let indices = sum(&|c| c.batches.iter().map(|b| b.triangles() * 3).sum());
    println!("{} cells: {batches} batches, {looks} looks, {vertices} vertices, {} triangles", cells.len(), indices / 3);
    let mut tiers: BTreeMap<(u8, u8, bool), (usize, usize)> = BTreeMap::new();
    for b in cells.values().flat_map(|c| &c.batches) {
        let e = tiers.entry((b.tier as u8, b.alpha as u8, b.two_sided)).or_default();
        e.0 += 1;
        e.1 += b.triangles();
    }
    println!("(tier, alpha, two-sided): (batches, triangles) {tiers:?}");
    // Views: from each cell's middle, four ways, a 75 degree wedge.
    let mut views: Vec<(usize, usize, usize, usize)> = Vec::new();
    for &(x, y) in cells.keys() {
        if (x + y * 3).rem_euclid(5) != 0 { continue }
        let eye = [x as f32 * 4096.0 + 2048.0, y as f32 * 4096.0 + 2048.0];
        for k in 0..4 {
            let turn = k as f32 * std::f32::consts::FRAC_PI_2;
            let (mut now, mut merged, mut tris) = (0, 0, 0);
            let mut looks = HashSet::new();
            for dx in -2..=2 {
                for dy in -2..=2 {
                    let Some(c) = cells.get(&(x + dx, y + dy)) else { continue };
                    let mut runs: BTreeMap<_, u16> = BTreeMap::new();
                    for b in &c.batches {
                        let d = [c.origin[0] + b.center[0] - eye[0], c.origin[1] + b.center[1] - eye[1]];
                        let away = (d[0] * d[0] + d[1] * d[1]).sqrt();
                        let limit = match b.tier { Tier::Small => small, Tier::Medium => small * 1.8, _ => far };
                        let off = (d[1].atan2(d[0]) - turn + 9.424778).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                        if away - b.radius > limit || (away > b.radius && off.abs() > 0.654 + (b.radius / away).min(1.0).asin()) { continue }
                        now += 1;
                        // The level drawn from there (`nvv_render::cooked::View`).
                        let level = (1..4).rev().find(|&l| away - b.radius >= nvv_cooked::LOD_ERRORS[l] * 628.0).unwrap_or(0);
                        tris += b.lods[level].count as usize / 3;
                        looks.insert((c.textures.get(b.texture as usize), b.alpha as u8, b.alpha_ref));
                        *runs.entry((b.tier as u8, b.alpha as u8, b.texture, b.alpha_ref, b.two_sided, b.uv_exp, b.page)).or_default() |= 1 << (b.cell & 15);
                    }
                    // Runs of chunks next to each other in Morton order.
                    for m in runs.values() {
                        let order: u16 = (0..16).filter(|c| m & (1 << c) != 0).map(|c: u16| 1 << ((c & 1) | (c >> 1 & 2) | (c << 1 & 4) | (c & 8))).sum();
                        merged += (order & !(order << 1)).count_ones() as usize;
                    }
                }
            }
            views.push((now, merged, looks.len(), tris));
        }
    }
    // What lies in memory around each cell: the textures and buffers of the 3x3 cells.
    let mut held: Vec<(usize, usize, i32, i32)> = Vec::new();
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    for &(x, y) in cells.keys() {
        let near: Vec<&CookedCell> = (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (x + dx, y + dy))).filter_map(|g| cells.get(&g)).collect();
        let names: HashSet<&str> = near.iter().flat_map(|c| c.textures.iter().map(|t| t.as_str())).collect();
        let textures = names.iter().map(|n| *sizes.entry(n).or_insert_with(|| nvv_cooked::read_texture(&dir, n).map_or(0, |b| b.len()))).sum();
        held.push((textures, near.iter().flat_map(|c| &c.pages).map(|p| p.vertices.len() + p.indices.len() * 2).sum(), x, y));
    }
    for (what, k) in [("textures", 0), ("buffers", 1)] {
        held.sort_by_key(|h| if k == 0 { h.0 } else { h.1 });
        let at = |q: f32| { let h = held[((held.len() - 1) as f32 * q) as usize]; format!("{:.1}", (if k == 0 { h.0 } else { h.1 }) as f64 / 1048576.0) };
        let most = held[held.len() - 1];
        println!("{what} of 3x3 cells, MiB: middle {}, 90% {}, 99% {}, most {} at ({}, {})", at(0.5), at(0.9), at(0.99), at(1.0), most.2, most.3);
    }
    let print = |name: &str, f: &dyn Fn(&(usize, usize, usize, usize)) -> usize| {
        let mut v: Vec<usize> = views.iter().map(f).collect();
        v.sort_unstable();
        println!("{name}: middle {}, 90% {}, 99% {}, most {}", v[v.len() / 2], v[v.len() * 9 / 10], v[v.len() * 99 / 100], v[v.len() - 1]);
    };
    print("draws as baked", &|v| v.0);
    print("draws, neighbouring chunks joined", &|v| v.1);
    print("looks in view (textures bound)", &|v| v.2);
    print("triangles", &|v| v.3);
    let _ = AlphaKind::Opaque;
}
