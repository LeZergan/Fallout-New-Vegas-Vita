// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! NVForever's descriptions of the game's files (GPL-3.0, clean-room), packed for the program (`src/inside.rs`).

use std::io::Write;
use std::path::Path;

fn main() {
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../nvforever");
    let mut all: Vec<(String, Vec<u8>)> = Vec::new();
    for d in ["fnv", "nif", "script"] {
        let from = root.join("schemas").join(d);
        println!("cargo:rerun-if-changed={}", from.display());
        for e in std::fs::read_dir(&from).unwrap_or_else(|e| panic!("{}: {e}", from.display())).flatten() {
            let name = e.file_name().into_string().unwrap();
            // Of the scripts' the tools read this alone.
            if name.ends_with(".json") && (d != "script" || name == "functions.json") {
                all.push((format!("{d}/{name}"), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    all.sort();
    let licence = root.join("LICENSE");
    println!("cargo:rerun-if-changed={}", licence.display());
    all.push(("LICENSE.txt".to_string(), std::fs::read(licence).unwrap()));
    let mut out = Vec::new();
    for (name, bytes) in &all {
        out.extend((name.len() as u32).to_le_bytes());
        out.extend((bytes.len() as u32).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(bytes);
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&out).unwrap();
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("inside.bin"), z.finish().unwrap()).unwrap();
}
