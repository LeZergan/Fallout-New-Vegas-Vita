//! How fast the packing of the cook is, over the packed files of a folder (each undone, and
//! packed again; it says when what comes out is not what was there).
//! Usage: pack_speed <folder> [most files]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let most = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(400usize);
    let mut dirs = vec![std::path::PathBuf::from(&args[0])];
    let mut payloads = Vec::new();
    while let Some(d) = dirs.pop() {
        for f in std::fs::read_dir(d).expect("a folder").flatten() {
            if f.path().is_dir() {
                dirs.push(f.path());
            } else if payloads.len() < most {
                let b = std::fs::read(f.path()).expect("a file");
                if let Ok(Some((filter, len, payload))) = nvv_cooked::codec::open(&b) {
                    payloads.push((filter, len, payload, b));
                }
            }
        }
    }
    let t = std::time::Instant::now();
    let (mut bytes, mut packed, mut other) = (0, 0, 0);
    for (filter, len, payload, was) in &payloads {
        let now = nvv_cooked::codec::seal(*len, *filter, payload);
        bytes += payload.len();
        packed += now.len();
        other += (now != *was) as usize;
    }
    let s = t.elapsed().as_secs_f64();
    println!("{} files, {:.1} MB to {:.1} MB in {s:.2} s: {:.1} MB/s, {other} not as they were", payloads.len(), bytes as f64 / 1e6, packed as f64 / 1e6, bytes as f64 / 1e6 / s);
}
