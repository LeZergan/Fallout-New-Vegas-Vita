// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What packing the single files of `<cooked>/data` would save, by kind of file, and what unpacking costs here.
//! Usage: pack_gain <cooked folder>
use nvv_cooked::{codec, datapack::DataPack};
use std::collections::BTreeMap;
fn main() {
    let pack = DataPack::open(std::path::Path::new(&std::env::args().nth(1).expect("a cooked folder"))).expect("its pack");
    let skip = ["wav", "mp3", "ogg", "mjpg", "bin", "gz", "jpg"];
    let files: Vec<_> = pack.files().into_iter().map(|(n, e)| (n.to_string(), e)).filter(|(n, _)| !skip.contains(&n.rsplit('.').next().unwrap())).enumerate()
        // One in ten of the faces and the items' pictures: there are thousands alike.
        .filter(|(k, (n, _))| k % 10 == 0 || !(n.ends_with(".fgm") || n.starts_with("ui/icons/"))).map(|(_, f)| f).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let all = std::sync::Mutex::new(BTreeMap::<String, [f64; 5]>::new());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| while let Some((n, e)) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                let b = pack.stored(*e).unwrap();
                let z = codec::pack(&b);
                let f = z[8];
                let mut t = f64::MAX;
                for _ in 0..5 {
                    let at = std::time::Instant::now();
                    let (f, len, p) = codec::open(&z).unwrap().unwrap();
                    let out = codec::unfilter(f, len, p).unwrap();
                    t = t.min(at.elapsed().as_secs_f64());
                    assert!(out == b, "{n}");
                }
                let top = format!("{}|{}{}", n.split('/').next().unwrap(), n.rsplit('.').next().unwrap(), if e.table { " table" } else { "" });
                let mut a = all.lock().unwrap();
                for k in [top, format!("~filter {f}"), "~all".into()] {
                    let r = a.entry(k).or_default();
                    for (r, v) in r.iter_mut().zip([1.0, b.len() as f64 / 1048576.0, z.len() as f64 / 1048576.0, t * 1e3, 0.0]) { *r += v }
                }
            });
        }
    });
    for (k, r) in all.into_inner().unwrap() {
        println!("{k:26} {:5} files {:8.2} -> {:7.2} MiB ({:3.0}%), unpacked in {:7.2} ms ({:.0} MiB/s)", r[0], r[1], r[2], r[2] / r[1] * 100.0, r[3], r[1] / r[3] * 1e3);
    }
}
