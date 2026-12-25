//! nvv-voices: the game's dialogue voices from the player's archives into the voice pack (`cooked/voice/voices.idx`
//! and its parts, `voicepack.rs`), named as the Vita looks them up (`newvitas/src/gametalk.rs`): the FNV-1a of the
//! lower-case archive path; the files' bytes as they are. Every response of every line of the chosen plugins in
//! every voice type that has a file for it, with the loose ones `nvv-dialogue` left.
//!
//! Usage: nvv-voices <Data dir> <cooked dir> [--dry] [--only plugin,plugin] <plugin>...
//! `--dry`: count and measure only. `--only`: just the lines of these plugins (default all).

use fnv_esm::{LoadOrder, Plugin};
use std::collections::BTreeMap;
use std::time::Instant;

#[path = "../voicelist.rs"]
mod voicelist;
#[path = "../voicepack.rs"]
mod voicepack;

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let dry = if let Some(i) = args.iter().position(|a| a == "--dry") {
        args.remove(i);
        true
    } else {
        false
    };
    let only: Option<Vec<String>> = args.iter().position(|a| a == "--only").map(|i| {
        let v = args.remove(i + 1);
        args.remove(i);
        v.split(',').map(|s| s.to_ascii_lowercase()).collect()
    });
    if args.len() < 3 {
        eprintln!("usage: nvv-voices <Data dir> <cooked dir> [--dry] [--only plugin,...] <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let data = std::path::PathBuf::from(&args[0]);
    let out_dir = std::path::PathBuf::from(&args[1]);
    let names: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(fnv_vfs::layers::file(&data, n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let vfs = fnv_vfs::layers::open(&data, &names);
    let list = voicelist::voices(&lo, &vfs, only.as_deref());
    let mut per_plugin: BTreeMap<&str, usize> = BTreeMap::new();
    for v in &list {
        *per_plugin.entry(&v.plugin).or_default() += 1;
    }
    for (p, n) in &per_plugin {
        println!("  {p:<28} {n:6} files");
    }
    println!("{} voice files found in {:.1} s", list.len(), t.elapsed().as_secs_f32());
    if dry {
        return;
    }
    // Cooking mods: only what they bring or change.
    let had = nvv_cook::over::over().map(|o| (o, voicepack::names(&o.base.join("voice"))));
    let game: Vec<(u64, String)> = list.into_iter().filter(|v| !had.as_ref().is_some_and(|(o, n)| n.contains(&v.key) && !o.touches(&v.path))).map(|v| (v.key, v.path)).collect();
    if had.is_some() && game.is_empty() {
        println!("no voice of the mods' own");
        return;
    }
    match voicepack::pack_voices(&out_dir.join("voice"), true, game, &|p| vfs.read(p)?.ok()) {
        Ok(s) => println!("{} voices, {:.1} MiB in {} parts, {} unreadable; {:.1} s", s.count, s.total_bytes as f64 / 1048576.0, s.parts, s.unread, t.elapsed().as_secs_f32()),
        Err(e) => {
            eprintln!("the voices could not be packed: {e}");
            std::process::exit(1);
        }
    }
}
