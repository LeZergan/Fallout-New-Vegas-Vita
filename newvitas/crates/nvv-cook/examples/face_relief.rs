// SPDX-License-Identifier: GPL-3.0-or-later
//! A made face of a cook as it is and with its race's relief, side by side:
//! `face_relief <Data dir> <cooked dir> <face.dds> <race's texture path> <out.ppm>`, plugins FalloutNV.esm.
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[0]), &["FalloutNV.esm"]);
    let bytes = nvv_cooked::read_plain_texture(std::path::Path::new(&a[1]), &a[2]).expect("face");
    let t = nvv_cooked::gputex::GpuTexture::parse(&bytes).expect("stored for the GPU");
    let (w, h, b) = t.rows().remove(0);
    let was = fnv_dds::decode_blocks(fnv_dds::Format::Dxt1, w, h, &b).expect("DXT1");
    let normal = vfs.read(&nvv_cook::relief::normal_path(&a[3]).expect("a path")).expect("normal map");
    let mut now = was.clone();
    assert!(nvv_cook::relief::raise(&mut now, w as usize, h as usize, &normal, nvv_cook::relief::strength(&a[3])));
    let mut out = format!("P6 {} {h} 255\n", w * 2).into_bytes();
    for y in 0..h as usize {
        for p in [&was, &now] {
            out.extend(p[y * w as usize * 4..][..w as usize * 4].chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]));
        }
    }
    std::fs::write(&a[4], out).expect("picture");
}
