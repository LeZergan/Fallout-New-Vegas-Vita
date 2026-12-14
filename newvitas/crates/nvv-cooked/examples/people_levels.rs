// SPDX-License-Identifier: GPL-3.0-or-later
//! How much the actor models' levels of detail save: `people_levels <cooked dir>`. Triangles at
//! each level, by the kind of batch, over all the models in the pack.

use nvv_cooked::{actors::ModelFile, texpak};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("the cooked folder"));
    let pack = texpak::Pack::open_stem(&dir.join(texpak::PACK_DIR), "models", true).expect("packs/models.idx");
    let mut sums = std::collections::BTreeMap::<String, (usize, [usize; 4])>::new();
    let mut worst = Vec::new();
    for e in pack.in_order() {
        let m = ModelFile::from_bytes(&pack.read_entry(e).expect("reads")).expect("a model");
        let mut all = [0; 4];
        for (k, b) in m.batches.iter().enumerate() {
            let mut t = [b.indices.len() / 3; 4];
            for (l, less) in m.levels.get(k).into_iter().flatten().enumerate() {
                t[l + 1] = if less.is_empty() { t[l] } else { less.len() / 3 };
            }
            let kind = format!("{} alpha {:02x}", if m.palette.len() > 4 { "body " } else { "thing" }, b.alpha);
            let s = sums.entry(kind).or_default();
            s.0 += 1;
            (0..4).for_each(|l| (s.1[l] += t[l], all[l] += t[l]).0);
        }
        if m.palette.len() > 4 {
            worst.push((all, e.key));
        }
    }
    for (k, (n, t)) in &sums {
        println!("{k}: {n} batches, {t:?} triangles, {:.0}% {:.0}% {:.0}%", t[1] as f32 * 100.0 / t[0] as f32, t[2] as f32 * 100.0 / t[0] as f32, t[3] as f32 * 100.0 / t[0] as f32);
    }
    worst.sort_by_key(|w| std::cmp::Reverse(w.0[3]));
    for (t, k) in worst.iter().take(6) {
        println!("{k:016x} {t:?}");
    }
    println!("bodies: {}, {:.0} triangles each", worst.len(), worst.iter().map(|w| w.0[0]).sum::<usize>() as f32 / worst.len() as f32);
}
