// SPDX-License-Identifier: GPL-3.0-or-later
//! The triangles of rooms at each level of detail, and which batches of the first one named hold
//! the most: `room_levels <cooked dir> [<cell id>...]` (none named: every room, the heaviest first).

use nvv_cooked::{dark, interiors, worldpak, CookedCell};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let rooms = interiors::InteriorData::read(&std::fs::read_to_string(dir.join("interiors/interiors.txt")).unwrap()).unwrap();
    let named: Vec<u32> = a[1..].iter().filter_map(|s| u32::from_str_radix(s, 16).ok()).collect();
    let mut all = Vec::new();
    for i in &rooms.interiors {
        if !named.is_empty() && !named.contains(&i.cell) {
            continue;
        }
        let Some(bytes) = worldpak::read(dir, &dir.join("interiors").join(interiors::file_name(i.cell))) else { continue };
        let Ok(c) = CookedCell::from_bytes(&bytes) else {
            println!("{}: not read", i.name);
            continue;
        };
        let sum: [u32; 4] = std::array::from_fn(|l| c.batches.iter().map(|b| b.lods[l].count / 3).sum());
        // What the glows' black parts are of that.
        let (mut b, mut pages) = (c.batches.clone(), c.pages.clone());
        let mut read = std::collections::HashMap::new();
        dark::leave_out_all(&mut b, &c.textures, &mut pages, |n| {
            read.entry(n.to_string()).or_insert_with(|| nvv_cooked::read_texture(dir, n).and_then(|t| dark::Lit::of_stored(&t)).map(std::sync::Arc::new)).clone()
        });
        let left: [u32; 4] = std::array::from_fn(|l| b.iter().map(|b| b.lods[l].count / 3).sum());
        all.push((sum, i.name.clone(), i.cell, c, left));
    }
    all.sort_by_key(|r| std::cmp::Reverse(r.0[0]));
    for (sum, name, cell, c, left) in all.iter().take(60) {
        println!("{cell:08X} {name}: {sum:?} triangles, {left:?} without black glows, {} batches", c.batches.len());
    }
    if let Some((_, _, _, c, _)) = all.first().filter(|_| named.len() == 1) {
        let mut by: Vec<_> = c.batches.iter().collect();
        by.sort_by_key(|b| std::cmp::Reverse(b.lods[0].count));
        for b in by.iter().take(40) {
            println!("  {:?} radius {:.0} at {:?} tier {:?} {:?} unlit {} emit {} {}", b.lods.map(|l| l.count / 3), b.radius, b.center.map(|v| v as i32), b.tier, b.alpha, b.unlit, b.emit, c.textures.get(b.texture as usize).map_or("-", |t| t));
        }
    }
}
