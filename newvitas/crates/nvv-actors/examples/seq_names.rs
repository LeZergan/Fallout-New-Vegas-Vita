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
        for q in fnv_nif::anim::sequences(&file, &dec) {
            let len = q.stop_time - q.start_time;
            let root = q.accum_root_name.clone();
            let moved = q.tracks.iter().find(|t| t.node_name == root).and_then(|t| match &t.data {
                fnv_nif::anim::TrackData::Transform(tt) => {
                    let a = tt.translation.sample(q.start_time)?;
                    let b = tt.translation.sample(q.stop_time)?;
                    Some(((b[0] - a[0]).hypot(b[1] - a[1]), b[2] - a[2]))
                }
                _ => None,
            });
            println!("{path}: {:?} {len:.3} s, root {root:?} moved {moved:?} = {:?} u/s", q.name, moved.map(|m| m.0 / len.max(0.001)));
        }
    }
}
