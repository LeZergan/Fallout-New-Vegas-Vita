//! Where two cooked clips put each bone (their first frames), in the bone's parent:
//! clip_pose <cooked dir> <skeleton> <clip> <clip>
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let sk = nvv_cooked::actors::SkeletonFile::from_bytes(&std::fs::read(dir.join("actors/skeletons").join(&a[1])).unwrap()).unwrap();
    let clips: Vec<_> = a[2..].iter().map(|n| nvv_cooked::actors::AnimFile::from_bytes(&nvv_cooked::texpak::read_actor_file(dir, "anims", n).expect("clip")).unwrap()).collect();
    for (b, bone) in sk.bones.iter().enumerate() {
        print!("{b:>3} {:<28} in {:>3?} rest {:?} {:?}", bone.name, bone.parent, bone.bind.t.map(|x| x.round()), bone.bind.q.map(|x| (x * 100.0).round() / 100.0));
        for c in &clips {
            match c.bones.iter().position(|&x| x as usize == b) {
                Some(k) => print!(" | {:?} {:?}", c.frames[0][k].t.map(|x| x.round()), c.frames[0][k].q.map(|x| (x * 100.0).round() / 100.0)),
                None => print!(" | -"),
            }
        }
        println!();
    }
}
