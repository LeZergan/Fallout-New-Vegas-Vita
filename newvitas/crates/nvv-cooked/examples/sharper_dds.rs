//! Writes the largest level of a room's textures as DDS files, as the plain pack has them and with
//! the larger levels (`fine`). Usage: sharper_dds <cooked dir> <cell id, hex> <out folder>
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dir, out) = (std::path::Path::new(&args[0]), std::path::Path::new(&args[2]));
    let cell = u32::from_str_radix(&args[1], 16).expect("a cell's id");
    nvv_cooked::fine::want(2, 2);
    let bytes = nvv_cooked::worldpak::read(dir, &dir.join("interiors").join(nvv_cooked::interiors::file_name(cell))).expect("the room");
    let cooked = nvv_cooked::CookedCell::from_bytes(&bytes).expect("a cooked cell");
    for n in &cooked.textures {
        for (which, b) in [("plain", nvv_cooked::read_texture(dir, n)), ("sharp", nvv_cooked::fine::sharper(dir, n, 2))] {
            let Some(t) = b.as_deref().and_then(nvv_cooked::gputex::GpuTexture::parse) else { continue };
            let (w, h, blocks) = t.rows().swap_remove(0);
            let mut dds = b"DDS ".to_vec();
            let mut head = [0u32; 31];
            (head[0], head[1], head[2], head[3], head[4]) = (124, 0x81007, h, w, blocks.len() as u32);
            (head[18], head[19], head[20], head[26]) = (32, 4, u32::from_le_bytes([b'D', b'X', b'T', b'0' + t.dxt]), 0x1000);
            dds.extend(head.iter().flat_map(|v| v.to_le_bytes()));
            dds.extend(blocks);
            std::fs::write(out.join(format!("{n}.{which}.dds")), dds).expect("written");
        }
    }
}
