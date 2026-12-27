// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! body_diff <cooked dir> <other cooked dir> <list of models>: which models of one name differ, and in what:
//! only their vertices' colours, or anything else (a re-cook that was to change skin tones alone).
use nvv_cooked::{actors::*, texpak::read_actor_file};
/// Each batch's texture and its triangles' corners without their colours, in no order.
fn shown(m: &ModelFile) -> Vec<(String, Vec<Vec<u8>>)> {
    m.batches.iter().map(|b| {
        let v = |i: u16| { let mut v = b.vertices[i as usize * VERTEX_BYTES..][..VERTEX_BYTES].to_vec(); v[24..27].fill(0); v };
        let mut t: Vec<Vec<u8>> = b.indices.chunks_exact(3).map(|t| { let c = [v(t[0]), v(t[1]), v(t[2])]; let k = (0..3).min_by_key(|k| &c[*k]).unwrap(); [&c[k][..], &c[(k + 1) % 3], &c[(k + 2) % 3]].concat() }).collect();
        t.sort();
        (m.textures.get(b.texture as usize).cloned().unwrap_or_default(), t)
    }).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (x, y) = (std::path::Path::new(&a[1]), std::path::Path::new(&a[2]));
    let (mut same, mut colour, mut joined, mut other, mut gone) = (0, 0, 0, 0, 0);
    for name in std::fs::read_to_string(&a[3]).unwrap().split_whitespace() {
        let (one, two) = name.split_once('=').unwrap_or((name, name));
        let of = |d, name: &str| read_actor_file(d, "models", name).and_then(|b| ModelFile::from_bytes(&b).ok());
        let (Some(p), Some(q)) = (of(x, one), of(y, two)) else { gone += 1; continue };
        // Everything but the colours, then the colours.
        let plain = |m: &ModelFile| {
            let mut m = m.clone();
            for b in m.batches.iter_mut() { for v in b.vertices.chunks_exact_mut(VERTEX_BYTES) { v[24..27].fill(0) } }
            m
        };
        if p == q { same += 1 }
        else if plain(&p) == plain(&q) { colour += 1 }
        else {
            // Joined otherwise at its corners is still one body: what its triangles show, one by one.
            if shown(&p) == shown(&q) { joined += 1; continue }
            other += 1; if other <= 12 { println!("{name}: batches {} {} textures {:?} {:?}", p.batches.len(), q.batches.len(), p.textures.iter().filter(|t| !q.textures.contains(t)).collect::<Vec<_>>(), q.textures.iter().filter(|t| !p.textures.contains(t)).collect::<Vec<_>>()) } }
    }
    println!("same {same}, colours only {colour}, and corners joined otherwise {joined}, otherwise {other}, unread {gone}");
}
