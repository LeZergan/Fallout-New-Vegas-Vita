// SPDX-License-Identifier: GPL-3.0-or-later
//! How many triangles a held weapon has at each level of detail, and which have no levels.
//! Usage: actor_levels <cooked>

use nvv_cooked::actors::ModelFile;

fn main() {
    let cooked = std::path::PathBuf::from(std::env::args().nth(1).expect("the cooked folder"));
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for e in std::fs::read_dir(cooked.join("weapon")).unwrap().flatten() {
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        for l in text.lines().filter(|l| l.starts_with("model ") || l.starts_with("model_mod ")) {
            let Some(model) = l.split(' ').find(|w| w.ends_with(".nvm")) else { continue };
            if !seen.insert(model.to_string()) {
                continue;
            }
            let Some(m) = nvv_cooked::texpak::read_actor_file(&cooked, "models", model).and_then(|b| ModelFile::from_bytes(&b).ok()) else { continue };
            let mut at = [0usize; 4];
            for (k, b) in m.batches.iter().enumerate() {
                let mut n = b.indices.len() / 3;
                at[0] += n;
                for l in 0..3 {
                    if let Some(less) = m.levels.get(k).map(|x| &x[l]).filter(|x| !x.is_empty()) {
                        n = less.len() / 3;
                    }
                    at[l + 1] += n;
                }
            }
            rows.push((at, m.batches.len(), m.levels.is_empty(), e.file_name().to_string_lossy().into_owned(), model.to_string()));
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0[2]));
    let sum = rows.iter().fold([0; 4], |s: [usize; 4], r| std::array::from_fn(|i| s[i] + r.0[i]));
    println!("{} models, triangles by level {sum:?}, {} without levels", rows.len(), rows.iter().filter(|r| r.2).count());
    for (at, batches, bare, file, model) in rows.iter().take(60) {
        println!("{at:?} {batches} batches {} {file} {model}", if *bare { "NO LEVELS" } else { "" });
    }
}
