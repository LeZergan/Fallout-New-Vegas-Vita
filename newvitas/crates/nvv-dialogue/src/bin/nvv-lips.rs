//! nvv-lips: the lip sync of the dialogue voices for the Vita. For every voice file
//! `nvv-voices` cooks (every response of every line of the chosen plugins, in every voice
//! type that has a file for it), its `.lip` beside it in the archives (NVForever
//! docs/spec-notes/lipsync.md §1), read by NVForever's `fnv_voice::lip` and kept as
//! `nvv_cooked::lips` keeps it, keyed by the voice's own name (the FNV-1a hash of its
//! lower-case archive path), in `lips/lips.idx` and `lips/lips.000`, ...
//!
//! Usage: nvv-lips <Data dir> <cooked dir> [--only plugin,plugin] <plugin>...

use fnv_esm::{LoadOrder, Plugin};
use std::collections::HashMap;
use std::time::Instant;

#[path = "../voicelist.rs"]
mod voicelist;

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let only: Option<Vec<String>> = args.iter().position(|a| a == "--only").map(|i| {
        let v = args.remove(i + 1);
        args.remove(i);
        v.split(',').map(|s| s.to_ascii_lowercase()).collect()
    });
    if args.len() < 3 {
        eprintln!("usage: nvv-lips <Data dir> <cooked dir> [--only plugin,...] <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let data = std::path::PathBuf::from(&args[0]);
    let out_dir = std::path::PathBuf::from(&args[1]);
    let names: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(fnv_vfs::layers::file(&data, n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let vfs = fnv_vfs::layers::open(&data, &names);
    let mut list = voicelist::voices(&lo, &vfs, only.as_deref());
    // Cooking mods: only what they bring or change.
    if let Some(o) = nvv_cook::over::over() {
        let had = nvv_cooked::lips::names(&o.base);
        list.retain(|v| !had.contains(&v.key) || o.touches(&fnv_voice::lip::lip_path(&v.path)));
        if list.is_empty() {
            println!("no voice of the mods' own");
            return;
        }
    }
    let voices = list.len();
    let read = nvv_cook::shared::each(&list, |v| {
        let bytes = vfs.read(&fnv_voice::lip::lip_path(&v.path))?.ok()?;
        let lip = fnv_voice::lip::Lip::parse(&bytes).ok().map(|l| nvv_cooked::lips::LipAnim::encode(l.start_frame, &l.frames));
        Some((bytes.len() as u64, lip))
    });
    let mut cooked: HashMap<u64, Vec<u8>> = HashMap::new();
    let (mut no_lip, mut bad, mut raw_bytes) = (0usize, 0usize, 0u64);
    for (v, got) in list.iter().zip(read) {
        match got {
            None => no_lip += 1,
            Some((n, lip)) => {
                raw_bytes += n;
                match lip {
                    Some(l) => drop(cooked.insert(v.key, l)),
                    None => bad += 1,
                }
            }
        }
    }
    let total: u64 = cooked.values().map(|b| b.len() as u64).sum();
    let n = cooked.len();
    let parts = nvv_cooked::lips::write_pack(&out_dir, cooked.into_iter().collect()).expect("lip pack");
    println!(
        "{voices} voice files: {n} lip animations ({:.1} MiB of .lip -> {:.1} MiB in {parts} parts), {no_lip} without a .lip, {bad} unreadable; {:.1} s",
        raw_bytes as f64 / 1048576.0,
        total as f64 / 1048576.0,
        t.elapsed().as_secs_f32()
    );
}
