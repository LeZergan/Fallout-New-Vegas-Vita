//! The sequences of models that change a look (colour, fade, texture offset, on and off) rather
//! than move a node: which shape, what of it, and its values.
//! Usage: look_tracks <Data dir> <nif schema dir> <plugins, comma separated> <file with model paths>

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&a[2])).unwrap();
    let plugins: Vec<&str> = a[3].split(',').collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[1]), &plugins);
    for path in std::fs::read_to_string(&a[4]).unwrap().lines() {
        let Some(bytes) = vfs.read(path) else { continue };
        let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&schema)) else { continue };
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
        println!("== {path}");
        for s in fnv_nif::anim::sequences(&file, &dec) {
            println!(" seq {} {:.2}..{:.2} cycle {}", s.name.clone().unwrap_or_default(), s.start_time, s.stop_time, s.cycle_type);
            for t in &s.tracks {
                let what = format!("  {} | {} | {}", t.node_name.clone().unwrap_or_default(), t.controller_type.clone().unwrap_or_default(), t.controller_id.clone().unwrap_or_default());
                let at = |k: usize| s.start_time + (s.stop_time - s.start_time) * k as f32 / 6.0;
                if let Some(v) = &t.values {
                    println!("{what}: {}", (0..7).map(|k| v.at(at(k)).map_or("-".into(), |v| if v[0] == v[1] && v[1] == v[2] { format!("{:.2}", v[0]) } else { format!("{:.2}/{:.2}/{:.2}", v[0], v[1], v[2]) })).collect::<Vec<String>>().join(" "));
                } else if let Some(b) = &t.bools {
                    println!("{what}: {}", (0..7).map(|k| format!("{:?}", b.at(at(k)))).collect::<Vec<String>>().join(" "));
                }
            }
        }
        for o in fnv_nif::scene::scene_objects(&file, &dec).iter().filter(|o| !o.is_node) {
            let Some(sh) = dec.get(o.block as i32) else { continue };
            let mut line = format!(" shape {}", o.name.clone().unwrap_or_default());
            for &p in sh.refs("properties").unwrap_or(&[]) {
                let Some(b) = dec.get(p) else { continue };
                if dec.is_a(p as usize, "NiMaterialProperty") {
                    line += &format!(" | material {p} emissive {:.2?} x {:?} alpha {:?}", b.floats("emissive_color"), b.float("emissive_mult"), b.float("alpha"));
                } else if dec.is_a(p as usize, "NiAlphaProperty") {
                    line += &format!(" | alpha flags {:x?} {:?}", b.int("flags"), b.int("threshold"));
                } else if dec.is_a(p as usize, "BSShaderNoLightingProperty") {
                    line += &format!(" | unlit {:?}", b.text("file_name"));
                } else if dec.is_a(p as usize, "BSShaderPPLightingProperty") {
                    let set = b.block_ref("texture_set").and_then(|s| dec.get(s));
                    line += &format!(" | lit {:?}", set.and_then(|s| s.list("textures")).map(|l| l.iter().take(3).map(|v| format!("{v:?}")).collect::<Vec<_>>()));
                }
            }
            println!("{line}");
        }
    }
}
