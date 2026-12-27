// SPDX-License-Identifier: GPL-3.0-or-later
//! The triangles of actor and object models at each level of detail, all their batches (glows and
//! hidden ones too): `model_levels <cooked dir> <model.nvm>...`, a line a batch and the sum.

use nvv_cooked::actors::ModelFile;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    for name in &a[1..] {
        let Some(m) = nvv_cooked::texpak::read_actor_file(dir, "models", name).and_then(|b| ModelFile::from_bytes(&b).ok()) else {
            println!("{name}: not read");
            continue;
        };
        let mut sum = [0; 4];
        for (k, b) in m.batches.iter().enumerate() {
            let counts: [usize; 4] = std::array::from_fn(|l| (0..l).rev().filter_map(|l| m.levels.get(k).map(|x| &x[l])).find(|x| !x.is_empty()).unwrap_or(&b.indices).len() / 3);
            (0..4).for_each(|l| sum[l] += counts[l]);
            println!("  {k}: alpha {:02X} {} vertices, {counts:?} {}", b.alpha, b.vertices.len() / nvv_cooked::actors::VERTEX_BYTES, m.textures.get(b.texture as usize).map_or("-", |t| t));
        }
        println!("{name}: {sum:?}");
    }
}
