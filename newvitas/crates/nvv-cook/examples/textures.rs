//! Lists textures of the game by a part of their path, with their size and format:
//! `sky_probe <Data dir> <part of a path>...`
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[0]), &["FalloutNV.esm"]);
    for p in vfs.list("textures\\").into_iter().filter(|p| a[1..].iter().any(|w| p.contains(w.as_str()))) {
        if let Some(d) = vfs.read(&p).as_deref().and_then(|b| fnv_dds::DdsHeader::parse(b).ok()) {
            println!("{}x{} {p}", d.width, d.height);
        }
    }
}
