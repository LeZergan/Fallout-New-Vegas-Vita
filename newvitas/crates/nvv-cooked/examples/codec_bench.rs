//! Cooked cells packed again: `codec_bench <cooked dir> [cells]` checks that every one comes
//! back the same and prints the sizes and reading speeds as zlib and as stored.
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let limit = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(200);
    let mut files = Vec::new();
    let mut dirs = vec![std::path::PathBuf::from(&a[1]).join("exterior")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() { dirs.push(e.path()) } else { files.push(e.path()) }
        }
    }
    files.sort();
    let step = (files.len() / limit).max(1);
    let (mut raw, mut old, mut new, mut told, mut tnew, mut n) = (0usize, 0usize, 0usize, 0.0, 0.0, 0);
    for f in files.iter().step_by(step) {
        let b = std::fs::read(f).unwrap();
        let t = Instant::now();
        let c = nvv_cooked::CookedCell::from_bytes(&b).unwrap();
        tnew += t.elapsed().as_secs_f64();
        assert!(c.to_packed().unwrap() == b, "{} differs", f.display());
        let x = nvv_cooked::unpack(&b).unwrap();
        let p = nvv_cooked::pack_small(&x);
        let t = Instant::now();
        assert!(nvv_cooked::CookedCell::from_bytes(&p).unwrap() == c);
        told += t.elapsed().as_secs_f64();
        raw += x.len(); old += p.len(); new += b.len(); n += 1;
    }
    let mib = |v: usize| v as f64 / (1 << 20) as f64;
    println!("{n} cells, {:.1} MiB raw", mib(raw));
    println!("zlib      {:.1} MiB ({:.1}%), read at {:.0} MiB/s", mib(old), old as f64 / raw as f64 * 100.0, mib(raw) / told);
    println!("NVZ2      {:.1} MiB ({:.1}%), read at {:.0} MiB/s", mib(new), new as f64 / raw as f64 * 100.0, mib(raw) / tnew);
}
