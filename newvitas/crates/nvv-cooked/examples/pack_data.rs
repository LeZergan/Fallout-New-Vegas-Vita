// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! pack_data <cooked dir>: puts the single files beside its data pack into it, as a cook ends.
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("a cooked folder"));
    println!("{:?}", nvv_cooked::datapack::write(&dir, &dir, true).expect("packed"));
}
