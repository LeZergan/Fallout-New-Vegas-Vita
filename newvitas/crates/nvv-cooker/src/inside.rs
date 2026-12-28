// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What this one program holds: the tools the steps name, which it runs as itself (`--tool <name> ...`), each a process
//! of its own; and the descriptions of the game's files they read (`build.rs`).

use std::io::Read;
use std::path::{Path, PathBuf};

const TOOLS: [(&str, fn()); 14] = [
    ("nvv-cook", nvv_cook::cook::main),
    ("nvv-texpak", nvv_cook::texpak::main),
    ("nvv-actors", nvv_actors::main),
    ("nvv-dialogue", nvv_dialogue::dialogue::main),
    ("nvv-gamesnap", nvv_dialogue::gamesnap::main),
    ("nvv-hostility", nvv_dialogue::hostility::main),
    ("nvv-lips", nvv_dialogue::lips::main),
    ("nvv-loading", nvv_dialogue::loading::main),
    ("nvv-navpieces", nvv_dialogue::navpieces::main),
    ("nvv-radio", nvv_dialogue::radio::main),
    ("nvv-voices", nvv_dialogue::voices::main),
    ("nvv-cjkfont", nvv_dialogue::cjkfont::main),
    ("nvv-music", nvv_music::main),
    ("nvv-navcook", nvv_navcook::main),
];

fn tool(name: &str) -> Option<fn()> {
    TOOLS.iter().find(|t| t.0 == name).map(|t| t.1)
}

pub fn has(name: &str) -> bool {
    tool(name).is_some()
}

/// Runs the tool this program was started as (`--tool <name>`), and says whether it was.
pub fn run() -> bool {
    let mut args = std::env::args().skip(1);
    if args.next().is_none_or(|a| a != "--tool") {
        return false;
    }
    let name = args.next().unwrap_or_default();
    match tool(&name) {
        Some(main) => main(),
        None => {
            eprintln!("--tool {name}: no such tool");
            std::process::exit(2);
        }
    }
    true
}

/// The files, by name.
fn files() -> Vec<(String, Vec<u8>)> {
    let mut all = Vec::new();
    flate2::read::DeflateDecoder::new(&include_bytes!(concat!(env!("OUT_DIR"), "/inside.bin"))[..]).read_to_end(&mut all).expect("packed by build.rs");
    let word = |at: usize| u32::from_le_bytes([all[at], all[at + 1], all[at + 2], all[at + 3]]) as usize;
    let (mut out, mut at) = (Vec::new(), 0);
    while at < all.len() {
        let (name, len) = (word(at), word(at + 4));
        let begin = at + 8 + name;
        out.push((String::from_utf8_lossy(&all[at + 8..begin]).into_owned(), all[begin..begin + len].to_vec()));
        at = begin + len;
    }
    out
}

/// The licence's text (GPL-3.0), which goes with the program.
pub fn licence() -> String {
    files().into_iter().find(|f| f.0 == "LICENSE.txt").map_or(String::new(), |f| String::from_utf8_lossy(&f.1).into_owned())
}

/// Puts the descriptions into the work folder of the cook in `out`, where the tools read them. Their folder.
pub fn schemas(out: &Path) -> std::io::Result<PathBuf> {
    let dir = out.join(crate::layer::WORK).join("schemas");
    for (name, bytes) in files().iter().filter(|f| f.0 != "LICENSE.txt") {
        let at = dir.join(name);
        if std::fs::read(&at).ok().as_ref() != Some(bytes) {
            std::fs::create_dir_all(at.parent().unwrap_or(&dir))?;
            std::fs::write(&at, bytes)?;
        }
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_of_the_steps_is_inside_and_so_are_the_descriptions() {
        for s in crate::parse_steps(crate::STEPS).unwrap() {
            assert!(s.tool.starts_with('@') || has(&s.tool), "{}", s.tool);
        }
        let names: Vec<String> = files().into_iter().map(|f| f.0).collect();
        for n in ["fnv/common.json", "nif/scene.json", "script/functions.json", "LICENSE.txt"] {
            assert!(names.iter().any(|x| x == n), "{n}");
        }
        assert!(licence().contains("GNU GENERAL PUBLIC LICENSE"));
    }
}
