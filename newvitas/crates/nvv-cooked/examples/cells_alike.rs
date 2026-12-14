// SPDX-License-Identifier: GPL-3.0-or-later
//! Whether every cell and room of a cook reads the same page by page as unpacked whole first:
//! `cells_alike <cooked dir>`. Names those that differ, and the biggest unpacked.

use nvv_cooked::{interiors, worldpak, CookedCell};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("the cooked folder"));
    let list = std::fs::read_to_string(dir.join("interiors").join("interiors.txt")).unwrap_or_default();
    let mut paths: Vec<_> = list
        .lines()
        .filter_map(|l| u32::from_str_radix(l.strip_prefix("interior ")?.split(' ').next()?, 16).ok())
        .map(|c| dir.join("interiors").join(interiors::file_name(c)))
        .collect();
    let worlds = std::fs::read_to_string(dir.join("worlds.txt")).unwrap_or_default();
    let worlds: std::collections::BTreeSet<u32> = worlds.split_whitespace().filter_map(|w| u32::from_str_radix(w, 16).ok()).chain([0x000D_A726]).collect();
    for w in worlds {
        for (x, y) in (-64..64).flat_map(|x| (-64..64).map(move |y| (x, y))) {
            paths.push(worldpak::cell_files(&dir, w, (x, y))[0].clone());
        }
    }
    let (mut same, mut bad, mut sizes) = (0, 0, Vec::new());
    let mut took = [std::time::Duration::ZERO; 2];
    for p in paths {
        let Some(b) = worldpak::read(&dir, &p) else { continue };
        let t = std::time::Instant::now();
        let raw = nvv_cooked::unpack(&b).expect("unpacks");
        let whole = CookedCell::from_bytes(&raw).expect("reads");
        took[0] += t.elapsed();
        let t = std::time::Instant::now();
        let pages = CookedCell::from_bytes(&b).expect("reads");
        took[1] += t.elapsed();
        if whole == pages && CookedCell::texture_names(&b).ok().as_ref() == Some(&whole.textures) {
            same += 1;
        } else {
            bad += 1;
            println!("not the same: {}", p.display());
        }
        sizes.push((raw.len(), p));
    }
    sizes.sort_by_key(|s| std::cmp::Reverse(s.0));
    for (n, p) in sizes.iter().take(8) {
        println!("{:.1} MiB {}", *n as f32 / 1048576.0, p.file_name().unwrap_or_default().to_string_lossy());
    }
    println!("{same} the same, {bad} not; whole {:.1?}, page by page {:.1?}", took[0], took[1]);
    std::process::exit((bad > 0) as i32);
}
