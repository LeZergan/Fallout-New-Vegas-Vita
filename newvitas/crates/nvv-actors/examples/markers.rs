//! Prints the furniture markers of models: markers <Data dir> <nif schema dir> <model path>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[1]), &["FalloutNV.esm"]);
    let nif = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&a[2])).expect("NIF schema");
    for p in &a[3..] {
        let Some(bytes) = vfs.read(p) else { println!("{p}: not found"); continue };
        for m in fnv_actor::furniture_facts::read_markers(&bytes, &nif).unwrap_or_default() {
            println!("{p}: offset {:?} orientation {} angle {:.3} ref {} {}", m.offset, m.orientation, m.angle(), m.ref_1, m.ref_2);
        }
    }
}
