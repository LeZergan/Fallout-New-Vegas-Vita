// SPDX-License-Identifier: GPL-3.0-or-later
//! What the larger texture levels (`nvv_cooked::fine`) cost where the player stands: the
//! textures of the cells around some places, plain and larger, in the GPU's memory and to read
//! here: `fine_cost <cooked dir> <world hex> <x,y>...`; then the people's of the fullest places.
use nvv_cooked::{fine, gputex::GpuTexture, CookedCell};
use std::collections::BTreeSet;
use std::path::Path;

/// MiB on the GPU, and ms to read (from the PC's memory after the first time).
fn weigh(dir: &Path, names: &BTreeSet<String>, people: u8, world: u8) -> (f64, f64) {
    fine::want(people, world);
    let t = std::time::Instant::now();
    let bytes: usize = names.iter().filter_map(|n| nvv_cooked::read_texture(dir, n)).map(|b| GpuTexture::parse(&b).map_or(b.len(), |t| t.chain.len())).sum();
    (bytes as f64 / 1048576.0, t.elapsed().as_secs_f64() * 1000.0)
}

fn show(dir: &Path, what: &str, names: &BTreeSet<String>) {
    weigh(dir, names, 2, 1);
    let all: Vec<String> = [(0, 0), (1, 0), (1, 1), (2, 1)].iter().map(|&(p, w)| { let (m, t) = weigh(dir, names, p, w); format!("x{} people x{} world: {m:.1} MiB {t:.0} ms", 1 << p, 1 << w) }).collect();
    println!("{what}: {} textures; {}", names.len(), all.join("; "));
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(&a[0]);
    let world = u32::from_str_radix(&a[1], 16).expect("world");
    for at in &a[2..] {
        let (x, y) = at.split_once(',').map(|(x, y)| (x.parse::<i32>().unwrap(), y.parse::<i32>().unwrap())).expect("x,y");
        let mut names = BTreeSet::new();
        for (dx, dy) in (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (dx, dy))) {
            if let Some(b) = nvv_cooked::worldpak::read(dir, &nvv_cooked::cell_path(dir, nvv_cooked::EXTERIOR_DIR, world, (x + dx, y + dy))) {
                names.extend(CookedCell::texture_names(&b).unwrap_or_default());
            }
        }
        show(dir, at, &names);
    }
    // People, by the cell of the world they stand in: the fullest three by three.
    let list = std::fs::read_to_string(dir.join("actors/actors.txt")).expect("actors.txt");
    let mut by: std::collections::HashMap<(i32, i32), Vec<String>> = Default::default();
    for l in list.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if let (false, Ok(x), Ok(y)) = (f[1].starts_with('I'), f[2].parse::<f32>(), f[3].parse::<f32>()) {
            by.entry(((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32)).or_default().push(f[10].to_string());
        }
    }
    let around = |c: (i32, i32)| -> Vec<String> { (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (c.0 + dx, c.1 + dy))).flat_map(|k| by.get(&k).cloned().unwrap_or_default()).collect() };
    let mut places: Vec<(usize, (i32, i32))> = by.keys().map(|k| (around(*k).len(), *k)).collect();
    places.sort_by(|a, b| b.cmp(a));
    for (n, c) in places.iter().step_by(12).take(4) {
        let mut names = BTreeSet::new();
        for m in around(*c) {
            if let Some(m) = nvv_cooked::texpak::read_actor_file(dir, "models", &m).and_then(|b| nvv_cooked::actors::ModelFile::from_bytes(&b).ok()) {
                names.extend(m.textures);
            }
        }
        show(dir, &format!("{n} people about {c:?}"), &names);
    }
}
