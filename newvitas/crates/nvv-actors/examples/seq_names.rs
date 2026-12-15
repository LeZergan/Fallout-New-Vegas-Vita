//! The controller sequences' names in clips. Usage: seq_names <Data dir> <NIF schema dir> <kf path>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&args[2])).unwrap();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&args[1]), &["FalloutNV.esm"]);
    for path in &args[3..] {
        let Some(bytes) = vfs.read(path) else {
            println!("{path}: not found");
            continue;
        };
        let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&schema)) else {
            println!("{path}: not a NIF");
            continue;
        };
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
        let names: Vec<_> = fnv_nif::anim::sequences(&file, &dec).into_iter().map(|q| q.name).collect();
        println!("{path}: {names:?}");
    }
}
