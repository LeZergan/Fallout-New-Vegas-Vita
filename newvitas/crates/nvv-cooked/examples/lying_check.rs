// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! lying_check <cooked dir> <one in how many>: finds what lies on what in every n-th cell on all processors, and says how long
//! it took and the checksum of what was found: a faster `nvv_cooked::lying::pairs` has to find the same.
use nvv_cooked::{lying, worldpak, CookedCell};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dir, step) = (std::path::Path::new(&a[1]), a[2].parse::<usize>().unwrap());
    nvv_cooked::datapack::mount(dir);
    let cells: Vec<_> = lying::cells(dir).into_iter().step_by(step).collect();
    let (next, out) = (std::sync::Mutex::new(cells.iter()), std::sync::Mutex::new((Vec::new(), 0.0, 0.0)));
    let t = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            s.spawn(|| loop {
                let Some(path) = next.lock().unwrap().next() else { break };
                let t = std::time::Instant::now();
                let Some(c) = worldpak::read(dir, path).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
                let read = t.elapsed().as_secs_f64();
                let found = lying::find(&c, path.parent().is_some_and(|p| p.ends_with("interiors")));
                let mut o = out.lock().unwrap();
                o.0.push(format!("{} {found:?}\n", path.file_name().unwrap().to_string_lossy()));
                (o.1, o.2) = (o.1 + read, o.2 + t.elapsed().as_secs_f64() - read);
            });
        }
    });
    let (mut l, read, find) = out.into_inner().unwrap();
    l.sort();
    if let Some(f) = a.get(3) { std::fs::write(f, l.concat()).unwrap() }
    println!("{} cells in {:.1} s; reading {read:.0} s and finding {find:.0} s of the processors", l.len(), t.elapsed().as_secs_f32());
}
