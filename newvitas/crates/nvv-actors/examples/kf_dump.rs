//! A clip's tracks as stored and as sampled, for checking what the cook reads from them.
//! Usage: kf_dump <Data dir> <NIF schema dir> <kf path> <hz> <node>...
//! Prints each named node's channel kinds (keys and their kind, or B-spline control
//! points), then its translation and rotation (degrees from the first sample) every
//! 1/<hz> s.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&a[1]);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&a[2])).unwrap();
    let plugins = ["FalloutNV.esm"];
    let mut vfs = nvv_cook::Vfs::open(&data, &plugins);
    let bytes = vfs.read(&a[3]).expect("kf");
    let hz: f32 = a[4].parse().unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next().expect("sequence");
    for node in &a[5..] {
        let Some(tt) = seq.tracks.iter().find(|t| t.node_name.as_deref() == Some(node.as_str())).and_then(|t| match &t.data {
            fnv_nif::anim::TrackData::Transform(tt) => Some(tt),
            _ => None,
        }) else {
            println!("{node}: no transform track");
            continue;
        };
        let kind = |c: &str| c.to_string();
        let tk = match &tt.translation {
            fnv_nif::anim::Channel::Keys(k) => kind(&format!("keys {:?} x{}", k.kind, k.keys.len())),
            fnv_nif::anim::Channel::BSpline { start, stop, spline } => format!("bspline {} points {start:.3}-{stop:.3}", spline.points.len() / spline.dim.max(1)),
            other => format!("{other:?}").chars().take(60).collect(),
        };
        let rk = match &tt.rotation {
            fnv_nif::anim::Channel::Keys(k) => format!("keys {:?} x{}", k.kind, k.keys.len()),
            fnv_nif::anim::Channel::BSpline { start, stop, spline } => format!("bspline {} points {start:.3}-{stop:.3}", spline.points.len() / spline.dim.max(1)),
            other => format!("{other:?}").chars().take(60).collect(),
        };
        println!("{node}: translation {tk}; rotation {rk}; euler {}", tt.euler.is_some());
        let n = ((seq.stop_time - seq.start_time) * hz).round() as usize;
        let q0 = tt.rotation_at(seq.start_time).unwrap_or([1.0, 0.0, 0.0, 0.0]);
        for f in 0..=n {
            let t = seq.start_time + f as f32 / hz;
            let p = tt.translation.sample(t).unwrap_or([0.0; 3]);
            let q = tt.rotation_at(t).unwrap_or([1.0, 0.0, 0.0, 0.0]);
            let dot: f32 = q.iter().zip(&q0).map(|(x, y)| x * y).sum();
            let ang = 2.0 * dot.abs().min(1.0).acos();
            println!("  {t:.4} t ({:.3} {:.3} {:.3}) q ({:.4} {:.4} {:.4} {:.4}) from first {:.3} deg", p[0], p[1], p[2], q[0], q[1], q[2], q[3], ang.to_degrees());
        }
    }
}
