//! What walking over the world asks of the memory card, counted from the packs' indexes: one
//! read a file, as before 2026-12-14, against neighbours read in one go (`texpak::runs`), and
//! that with what the heap keeps (`keep`). Milliseconds are a model, not a measurement: 57 ms
//! to open a part, 11.7 MiB/s (both measured on the device), and 1 ms a read (assumed).
//! Usage: walk_reads <cooked dir> <x0> <y0> <x1> <y1> [there-and-back]

use nvv_cooked::texpak::{self, Entry};
use nvv_cooked::{nav::MAIN_WORLD, worldpak, CookedCell};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Default)]
struct Card {
    parts: usize,
    open: VecDeque<(u8, u16)>,
    opens: u64,
    reads: u64,
    bytes: u64,
    waits: u64,
    worst: f64,
}

impl Card {
    fn ms(&self) -> f64 {
        self.opens as f64 * 57.0 + self.reads as f64 + self.bytes as f64 / (11.7 * 1048576.0) * 1000.0
    }
    fn read(&mut self, pack: u8, part: u16, bytes: u64) {
        if let Some(i) = self.open.iter().position(|o| *o == (pack, part)) {
            self.open.remove(i);
        } else {
            self.opens += 1;
        }
        self.open.push_back((pack, part));
        if self.open.iter().filter(|o| o.0 == pack).count() > self.parts {
            let i = self.open.iter().position(|o| o.0 == pack).unwrap();
            self.open.remove(i);
        }
        self.reads += 1;
        self.bytes += bytes;
    }
    fn entries(&mut self, pack: u8, mut e: Vec<Entry>, merged: bool) {
        e.sort_unstable_by_key(|e| (e.part, e.offset));
        if merged {
            for r in texpak::runs(&e) {
                let (a, b) = (e[r.start], e[r.end - 1]);
                self.read(pack, a.part, (b.offset + b.len - a.offset) as u64);
            }
        } else {
            e.iter().for_each(|e| self.read(pack, e.part, e.len as u64));
        }
    }
}

/// Files in memory, the longest unused dropped over `most` bytes.
#[derive(Default)]
struct Lru(HashMap<(u8, u64), (u64, u64)>, u64);
impl Lru {
    fn has(&mut self, k: (u8, u64)) -> bool {
        self.1 += 1;
        let now = self.1;
        self.0.get_mut(&k).map(|f| f.0 = now).is_some()
    }
    fn add(&mut self, k: (u8, u64), len: u64, most: u64, held: &HashSet<u64>) {
        self.1 += 1;
        self.0.insert(k, (self.1, len));
        while self.0.values().map(|f| f.1).sum::<u64>() > most {
            let Some(old) = self.0.iter().filter(|(k, _)| !held.contains(&k.1)).min_by_key(|(_, f)| f.0).map(|(k, _)| *k) else { break };
            self.0.remove(&old);
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let n: Vec<i32> = a[1..5].iter().map(|s| s.parse().unwrap()).collect();
    let (world, tex) = (worldpak::pack(dir).expect("world pack"), texpak::pack(dir).expect("texture pack"));
    let steps = (n[2] - n[0]).abs().max((n[3] - n[1]).abs()).max(1);
    let mut path: Vec<(i32, i32)> = (0..=steps).map(|i| (n[0] + (n[2] - n[0]) * i / steps, n[1] + (n[3] - n[1]) * i / steps)).collect();
    if a.len() > 5 {
        path.extend(path.clone().into_iter().rev().skip(1));
    }
    let files = |g| -> Vec<Entry> {
        worldpak::cell_files(dir, MAIN_WORLD, g).iter().filter_map(|p| world.find(worldpak::key(&p.strip_prefix(dir).unwrap().to_string_lossy()))).collect()
    };
    let mut named: HashMap<(i32, i32), Vec<Entry>> = HashMap::new();
    let mut textures = |g| -> Vec<Entry> {
        named
            .entry(g)
            .or_insert_with(|| {
                let b = worldpak::read(dir, &worldpak::cell_files(dir, MAIN_WORLD, g)[0]);
                b.and_then(|b| CookedCell::texture_names(&b).ok()).unwrap_or_default().iter().filter_map(|n| tex.entry(n)).collect()
            })
            .clone()
    };
    for (name, merged, keep, parts) in [("one read a file", false, 0u64, 6), ("neighbours together", true, 0, 16), ("and 24 MiB kept, reading ahead", true, 24 << 20, 16)] {
        let (mut card, mut idle) = (Card { parts, ..Default::default() }, Card { parts, ..Default::default() });
        let (mut gpu, mut mem) = (Lru::default(), Lru::default());
        let mut cells: HashSet<(i32, i32)> = HashSet::new();
        for (at, &c) in path.iter().enumerate() {
            let near = |g: (i32, i32), r: i32| (g.0 - c.0).abs() <= r && (g.1 - c.1).abs() <= r;
            cells.retain(|g| near(*g, 2));
            let before = card.ms();
            let mut place = |g: (i32, i32), card: &mut Card, gpu: &mut Lru, mem: &mut Lru, held: Option<&HashSet<u64>>| {
                let none = HashSet::new();
                let mut want = |pack: u8, mut e: Vec<Entry>, card: &mut Card| {
                    e.retain(|e| !mem.has((pack, e.key)));
                    if keep > 0 {
                        e.iter().filter(|e| (e.len as u64) <= keep / 2).for_each(|e| mem.add((pack, e.key), e.len as u64, keep, &none));
                    }
                    card.entries(pack, e, merged);
                };
                want(0, files(g), card);
                let mut t = textures(g);
                t.retain(|e| !gpu.has((1, e.key)));
                want(1, t.clone(), card);
                if let Some(held) = held {
                    t.iter().for_each(|e| gpu.add((1, e.key), e.len as u64 * 5 / 4, 34 << 20, held));
                }
            };
            for g in (-1..=1).flat_map(|y| (-1..=1).map(move |x| (c.0 + x, c.1 + y))) {
                if cells.insert(g) {
                    let held: HashSet<u64> = cells.iter().flat_map(|g| named_keys(dir, &tex, *g)).collect();
                    place(g, &mut card, &mut gpu, &mut mem, Some(&held));
                }
            }
            if at > 0 {
                // The first block is a loading screen, not a walk.
                card.worst = card.worst.max(card.ms() - before);
                card.waits += u64::from(card.ms() - before > 1000.0);
            } else {
                println!("{name}: the first 9 cells: {} reads, {} opens, {:.1} MiB, {:.0} ms", card.reads, card.opens, card.bytes as f64 / 1048576.0, card.ms());
                card = Card { parts, open: card.open.clone(), ..Default::default() };
            }
            if let (true, Some(&next)) = (keep > 0, path.get(at + 1)) {
                // The cells one further, those on the way first.
                let mut ring: Vec<(i32, i32)> = (-2..=2).flat_map(|y| (-2..=2).map(move |x| (c.0 + x, c.1 + y))).filter(|g| !near(*g, 1) && !cells.contains(g)).collect();
                ring.sort_by_key(|g| (g.0 - next.0).pow(2) + (g.1 - next.1).pow(2));
                for g in ring.into_iter().take(6) {
                    place(g, &mut idle, &mut gpu, &mut mem, None);
                }
            }
        }
        println!(
            "{name}: walking {} cells: {} reads, {} opens, {:.1} MiB, {:.0} ms waited for, worst step {:.0} ms, {} steps over a second; ahead of need {} reads, {:.1} MiB, {:.0} ms",
            path.len() - 1, card.reads, card.opens, card.bytes as f64 / 1048576.0, card.ms(), card.worst, card.waits, idle.reads, idle.bytes as f64 / 1048576.0, idle.ms()
        );
    }
}

fn named_keys(dir: &std::path::Path, tex: &texpak::Pack, g: (i32, i32)) -> Vec<u64> {
    thread_local!(static NAMED: std::cell::RefCell<HashMap<(i32, i32), Vec<u64>>> = Default::default());
    NAMED.with_borrow_mut(|n| {
        n.entry(g)
            .or_insert_with(|| {
                let b = worldpak::read(dir, &worldpak::cell_files(dir, MAIN_WORLD, g)[0]);
                b.and_then(|b| CookedCell::texture_names(&b).ok()).unwrap_or_default().iter().filter_map(|n| tex.entry(n)).map(|e| e.key).collect()
            })
            .clone()
    })
}
