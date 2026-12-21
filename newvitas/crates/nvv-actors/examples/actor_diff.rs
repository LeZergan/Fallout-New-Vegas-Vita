// SPDX-License-Identifier: GPL-3.0-or-later
//! Which cooked actor files a re-cook changed: every file of `<new>/actors/{models,anims,parts}`
//! against the same name in `<old>` (read as the game reads it: its packs first). A model is
//! compared with the levels of detail `nvv-texpak` gives it (`nvv_cook::people`), as packed.
//! Text files of `<new>/actors` are compared line for line; textures by name only (packing
//! converts them).
//!
//! Usage: actor_diff <old cooked dir> <new cooked dir> [<list of changed files to write>]
//! The list holds `<sub>/<name>` lines, the files a copy of `<old>` must take from `<new>`.

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: actor_diff <old cooked dir> <new cooked dir> [changed list]");
        std::process::exit(2);
    }
    let (old, new) = (Path::new(&args[0]), Path::new(&args[1]));
    let actors = new.join(nvv_cooked::actors::ACTOR_DIR);
    let faces = nvv_cook::people::faces(&std::fs::read_to_string(actors.join("faces.txt")).unwrap_or_default());
    let mut changed: Vec<String> = Vec::new();
    for sub in nvv_cooked::texpak::ACTOR_FOLDERS {
        let (mut same, mut differ, mut missing) = (0, 0, 0);
        let Ok(dir) = std::fs::read_dir(actors.join(sub)) else { continue };
        let mut names: Vec<String> = dir.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect();
        names.sort();
        for name in names {
            let bytes = std::fs::read(actors.join(sub).join(&name)).expect("new file");
            let packed = if sub == "models" {
                let face = nvv_cooked::texpak::key_of_any(&name).and_then(|k| faces.get(&k)).map_or(&[][..], Vec::as_slice);
                nvv_cook::people::with_levels(&bytes, face).unwrap_or(bytes)
            } else {
                bytes
            };
            match nvv_cooked::texpak::read_actor_file(old, sub, &name) {
                Some(o) if o == packed => same += 1,
                Some(_) => {
                    differ += 1;
                    changed.push(format!("{sub}/{name}"));
                    println!("changed {sub}/{name}");
                }
                None => {
                    missing += 1;
                    changed.push(format!("{sub}/{name}"));
                    println!("new {sub}/{name}");
                }
            }
        }
        println!("actors/{sub}: {same} the same, {differ} changed, {missing} not in the old cook");
    }
    if let Ok(dir) = std::fs::read_dir(&actors) {
        let mut files: Vec<_> = dir.filter_map(|e| e.ok()).filter(|e| e.path().is_file()).collect();
        files.sort_by_key(|e| e.file_name());
        for e in files {
            let name = e.file_name().to_string_lossy().to_string();
            let a = std::fs::read_to_string(e.path()).unwrap_or_default();
            let b = std::fs::read_to_string(old.join(nvv_cooked::actors::ACTOR_DIR).join(&name)).unwrap_or_default();
            let la: std::collections::HashSet<&str> = a.lines().collect();
            let lb: std::collections::HashSet<&str> = b.lines().collect();
            println!("actors/{name}: {} lines, {} not in the old, {} old lines not here", la.len(), la.difference(&lb).count(), lb.difference(&la).count());
        }
    }
    if let Some(list) = args.get(2) {
        std::fs::write(list, changed.iter().map(|c| format!("{c}\n")).collect::<String>()).expect("write list");
    }
}
