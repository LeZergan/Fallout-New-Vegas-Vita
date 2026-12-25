//! Where a node of a weapon's model is, as the cooker writes it on a `muzzle` line.
//! cargo run -p nvv-mesh --example node_place -- <schema dir> <Meshes.bsa> <model path part>...
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let schema = fnv_nif::Schema::load_dir(std::path::Path::new(&a[0])).unwrap();
    let mut bsa = fnv_bsa::Archive::open(&a[1]).unwrap();
    let entries: Vec<(String, fnv_bsa::FileRecord)> = bsa.entries().map(|e| (e.path().to_ascii_lowercase(), e.record.clone())).collect();
    for (path, rec) in entries.iter().filter(|(p, _)| p.ends_with(".nif") && a[2..].iter().any(|w| p.contains(&w.to_ascii_lowercase()))) {
        let data = bsa.extract(rec).unwrap();
        let place = |names: &[&str]| {
            nvv_mesh::node_transform(&data, &schema, names).map_or("none".to_string(), |t| {
                let join = |v: &[f32], n: usize| v.iter().map(|x| format!("{x:.n$}")).collect::<Vec<_>>().join(" ");
                format!("{} {} {}", join(&t.rotation, 5), join(&t.translation, 3), t.scale)
            })
        };
        println!("{path}\n  ProjectileNode {}\n  ##ProjectileNode {}", place(&["ProjectileNode"]), place(&["##ProjectileNode"]));
    }
}
