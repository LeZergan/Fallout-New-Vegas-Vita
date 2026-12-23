//! Which shape each entry of the records' texture lists goes to, with particle systems counted
//! as geometry and without: `<record>|<model>|<3D name>|<3D index>` a line on the input.
//! Usage: swap_survey <Data dir> <schema dir> <list> <plugin>...
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let plugins: Vec<&str> = a[3..].iter().map(|s| s.as_str()).collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[0]), &plugins);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&a[1])).expect("schema");
    let (mut with, mut without, mut all) = (0, 0, 0);
    for l in std::fs::read(&a[2]).expect("list").split(|b| *b == b'\n').map(|l| String::from_utf8_lossy(l).to_string()) {
        let f: Vec<&str> = l.trim().split('|').collect();
        let [record, model, name, index] = f[..] else { continue };
        let Some(data) = vfs.read(&format!("meshes\\{}", model.to_ascii_lowercase())) else { continue };
        let Ok(file) = fnv_nif::file::NifFile::parse(&data, Some(&schema)) else { continue };
        let dec = fnv_nif::scene::Decoded::new(&file, &data, &schema);
        let objects = fnv_nif::scene::scene_objects(&file, &dec);
        let at = |particles: bool| {
            let order = nvv_mesh::swaps::order(&objects, &|b| particles && dec.is_a(b, "NiGeometry"));
            let b = index.parse::<usize>().ok().and_then(|i| order.get(i).copied())?;
            dec.get(b as i32).and_then(|s| s.text("name")).map(str::to_string)
        };
        let (new, old) = (at(true), at(false));
        let same = |n: &Option<String>| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name));
        all += 1;
        with += same(&new) as u32;
        without += same(&old) as u32;
        if new != old {
            println!("{record} {model}: {name} at {index}: {old:?} -> {new:?}");
        }
    }
    println!("{all} entries; the shape at the index bears the entry's name: {with} with particles counted, {without} without");
}
