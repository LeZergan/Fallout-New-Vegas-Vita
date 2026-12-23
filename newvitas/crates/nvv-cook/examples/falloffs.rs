//! The view-angle falloffs of the placed models (`nvv_mesh::falloff`): which there are, how
//! many shapes have each and one of the models.
//! With NVV_COOKED set: also the moving objects' models (`actors/objects.txt`) that have one.
//! Usage: falloffs <Data dir> <nif schema dir> <plugin>...

use std::collections::{BTreeMap, HashMap, HashSet};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&args[1]);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&args[2])).unwrap();
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&data, &plugins, 16 << 20).unwrap();
    let mut vfs = nvv_cook::Vfs::open(&data, &plugins);
    let mut seen = HashSet::new();
    let mut found: BTreeMap<String, (usize, usize, String)> = BTreeMap::new();
    let mut bases: HashMap<u32, usize> = HashMap::new();
    let moving = std::env::var("NVV_COOKED").ok().and_then(|c| std::fs::read_to_string(format!("{c}/actors/objects.txt")).ok()).map(|t| nvv_cooked::objects::Objects::refs(&t)).unwrap_or_default();
    let mut moved: HashMap<u32, usize> = HashMap::new();
    for cell in &store.cells {
        for r in store.load_cell(cell).unwrap().records.iter().filter(|r| &r.header.sig == b"REFR") {
            if let Some(p) = nvv_esm::typed::placement(r, &store.remapper(r.plugin)).filter(|p| !p.deleted()) {
                *bases.entry(p.base).or_default() += 1;
                if moving.contains(&p.form_id) {
                    *moved.entry(p.base).or_default() += 1;
                }
            }
        }
    }
    for (base, n) in bases {
        let Some(path) = store.model_of(base).ok().flatten() else { continue };
        if path.ends_with(".spt") {
            continue;
        }
        seen.insert(path.clone());
        let Some(m) = vfs.read(&path).and_then(|b| nvv_mesh::extract(&b, &schema).ok()) else { continue };
        if let Some(k) = moved.get(&base).filter(|_| m.parts.iter().any(|p| p.falloff.is_some())) {
            println!("moving: {k} x {path}");
        }
        for p in &m.parts {
            let Some(f) = p.falloff else { continue };
            let e = found.entry(format!("{f:?}")).or_insert((0, 0, path.clone()));
            e.0 += 1;
            e.1 += n;
        }
    }
    println!("{} models, {} falloffs", seen.len(), found.len());
    for (f, (shapes, refs, path)) in &found {
        println!("{f}  {shapes} shapes, {refs} placed, e.g. {path}");
    }
}
