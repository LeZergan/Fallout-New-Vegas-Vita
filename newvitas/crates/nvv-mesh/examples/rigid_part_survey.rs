//! Rigid (unskinned) shapes of the actor parts under a folder: their ancestor chain and
//! where the cooker puts them, against the skeleton's bones.
//! cargo run -p nvv-mesh --example rigid_part_survey -- <schema dir> <Meshes.bsa> <folder text> <skeleton path>
use fnv_nif::scene::{scene_objects, Decoded};
use fnv_nif::{NifFile, Schema};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let schema = Schema::load_dir(std::path::Path::new(&a[0])).unwrap();
    let mut bsa = fnv_bsa::Archive::open(&a[1]).unwrap();
    let want = a[2].to_ascii_lowercase();
    let entries: Vec<(String, fnv_bsa::FileRecord)> = bsa.entries().map(|e| (e.path(), e.record.clone())).collect();
    let skel_path = a[3].to_ascii_lowercase();
    let (_, rec) = entries.iter().find(|(p, _)| p.to_ascii_lowercase() == skel_path).expect("skeleton");
    let sk = nvv_mesh::actor::skeleton(&bsa.extract(rec).unwrap(), &schema).unwrap();
    for name in ["Bip01 Head", "Bip01 Neck1", "Bip01", "EyesBlue", "EyesOneBlue", "Eyes", "Bip01 HeadEyes"] {
        if let Some(&b) = sk.by_name.get(name) {
            let parent = sk.bones[b].parent.map(|p| sk.bones[p].name.clone());
            println!("skeleton {name}: parent {parent:?} local {:?} world {:?}", sk.bones[b].local, sk.bones[b].world);
        }
    }
    for (path, rec) in &entries {
        let lp = path.to_ascii_lowercase();
        if !lp.contains(&want) || !lp.ends_with(".nif") || lp == skel_path {
            continue;
        }
        let data = bsa.extract(rec).unwrap();
        let Ok(file) = NifFile::parse(&data, Some(&schema)) else { continue };
        let dec = Decoded::new(&file, &data, &schema);
        let objects = scene_objects(&file, &dec);
        let rigid: Vec<_> = objects
            .iter()
            .filter(|o| !o.is_node)
            .filter(|o| dec.get(o.block as i32).is_some_and(|s| s.block_ref("data").is_some() && s.block_ref("skin_instance").filter(|&r| r >= 0).is_none()))
            .collect();
        if rigid.is_empty() {
            continue;
        }
        println!("== {path}");
        for o in rigid {
            let s = dec.get(o.block as i32).unwrap();
            let m = fnv_nif::scene::mesh_data(dec.get(s.block_ref("data").unwrap()).unwrap());
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in &m.positions {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            println!("  shape {:?} {} verts, raw bounds {lo:?}..{hi:?}, own {:?}", o.name, m.positions.len(), o.transform);
            let mut cur = o.parent;
            while let Some(p) = cur {
                let Some(n) = objects.iter().find(|x| x.block == p) else { break };
                let in_sk = n.name.as_ref().is_some_and(|x| sk.by_name.contains_key(x));
                println!("    under {:?} {} (skeleton bone: {in_sk}) {:?}", n.name, n.type_name, n.transform);
                cur = n.parent;
            }
        }
        if let Ok((shapes, _)) = nvv_mesh::actor::part_shapes_framed(&data, &schema, &sk, false, None, &[], lp.starts_with("meshes\\creatures\\"), &mut |_, _, _| {}) {
            for s in shapes.iter().filter(|s| !s.skinned) {
                let c = s.positions.iter().fold([0.0f32; 3], |acc, p| [acc[0] + p[0], acc[1] + p[1], acc[2] + p[2]]).map(|x| x / s.positions.len().max(1) as f32);
                println!("  cooked {:?} centre {c:?} on bone {}", s.name, sk.bones[s.bones[0][0] as usize].name);
                if s.positions.len() == 72 {
                    for half in s.positions.chunks(36) {
                        let h = half.iter().fold([0.0f32; 3], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2]]).map(|x| x / 36.0);
                        println!("    ball centre {h:?}");
                    }
                }
            }
        }
    }
}
