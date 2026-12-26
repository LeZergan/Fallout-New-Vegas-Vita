//! Prints files of a cooked folder as they were before packing (and a path's short name).
//! Usage: cat_cooked <cooked dir> <file in it>...

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    nvv_cooked::datapack::mount(std::path::Path::new(&a[0]));
    let mut out = std::io::stdout().lock();
    for f in &a[1..] {
        match nvv_cooked::files::read(std::path::Path::new(&a[0]).join(f)) {
            Ok(b) => std::io::Write::write_all(&mut out, &b).unwrap(),
            Err(e) => eprintln!("{f}: {e}"),
        }
    }
}
