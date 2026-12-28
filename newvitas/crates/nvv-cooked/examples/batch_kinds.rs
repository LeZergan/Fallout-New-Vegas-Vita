// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What the batches of a cooked cell are: `batch_kinds <file.nvc>`, how many of each look.
fn main() {
    let c = nvv_cooked::CookedCell::from_bytes(&std::fs::read(std::env::args().nth(1).expect("file")).expect("read")).expect("cell");
    let mut kinds = std::collections::BTreeMap::<String, (usize, usize)>::new();
    for b in &c.batches {
        let e = kinds.entry(format!("{:?} {:?} ref {} layer? unlit {} emit {} two {}", b.tier, b.alpha, b.alpha_ref, b.unlit, b.emit, b.two_sided)).or_default();
        *e = (e.0 + 1, e.1 + b.triangles());
    }
    println!("{} batches, {} textures, {} pages", c.batches.len(), c.textures.len(), c.pages.len());
    kinds.iter().for_each(|(k, n)| println!("{:6} {:8} {k}", n.0, n.1));
}
