// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! same_plane <cooked dir> [part of a cell file's name]: what shares a plane with what (`nvv_cooked::lying`), the most first.
use nvv_cooked::{lying, worldpak, CookedCell};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let part = a.get(2).cloned().unwrap_or_default();
    let mut all = Vec::new();
    let mut same = (0.0, 0.0);
    for path in lying::cells(dir).iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains(&part))) {
        let Some(c) = worldpak::read(dir, path).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
        for p in lying::pairs(&c, std::env::args().any(|a| a == "room")).0 {
            let (x, y) = (&c.batches[p.a], &c.batches[p.b]);
            let t = |t: u16| c.textures.get(t as usize).cloned().unwrap_or_default();
            if x.texture == y.texture { same.0 += p.shared } else { same.1 += p.shared }
            all.push((p.shared, format!("{} {} and {} | {} {} | {:?}", path.file_name().unwrap().to_string_lossy(), p.a, p.b, t(x.texture), t(y.texture), x.center.map(f32::round))));
        }
    }
    all.sort_by(|x, y| y.0.total_cmp(&x.0));
    for (s, l) in all.iter().take(4000) { println!("{s:.0} {l}") }
    eprintln!("{} pairs; {:.0} square units of one texture on itself, {:.0} of two", all.len(), same.0, same.1);
}
