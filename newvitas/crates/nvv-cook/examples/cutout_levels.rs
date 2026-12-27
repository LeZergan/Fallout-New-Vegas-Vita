// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What the smaller levels of the pictures with clear parts keep of them: `cutout_levels <Data> <cook> [alpha [after]]`.
//! A line each: the format, the size, the share that passes the test at the whole one and at each smaller level.
use fnv_dds::Dds;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let of = nvv_cooked::files::read_to_string(std::path::Path::new(&a[1]).join(nvv_cooked::lists::CUTOUTS)).unwrap_or_default();
    let of: std::collections::HashSet<&str> = of.lines().filter_map(|l| l.split(' ').next()).collect();
    let test: u8 = a.get(2).and_then(|t| t.parse().ok()).unwrap_or(128);
    let after = a.get(3).is_some_and(|w| w == "after");
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[0]), &["FalloutNV.esm"]);
    for p in vfs.list("textures\\") {
        if !of.contains(nvv_cook::hash_name(&p).trim_end_matches(".dds")) {
            continue;
        }
        let Some(b) = vfs.read(&p) else { continue };
        // `after`: as the pack stores them (nvv_cooked::thin).
        let b = if after { nvv_cooked::thin::keep(&b).unwrap_or_else(|| b.to_vec()) } else { b.to_vec() };
        let Ok(d) = Dds::parse(&b) else { continue };
        let share: Vec<String> = (0..d.levels.first().map_or(0, |l| l.len())).filter_map(|l| nvv_cook::cutout::alpha_of(&d, l))
            .map(|(v, _, _)| format!("{:.3}", v.iter().filter(|x| **x >= test).count() as f32 / v.len() as f32)).collect();
        println!("{:?}\t{}x{}\t{}\t{p}", d.format, d.header.width, d.header.height, share.join(" "));
    }
}
