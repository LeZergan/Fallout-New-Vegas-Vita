// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! One NPC's face as our rules make it beside the same from the game's own baked picture (pictures as PPM files).
//! Usage: face_picture <Data dir> <ESM schema dir> <NPC base id, hex> <out prefix>
use fnv_actor::{facegen::{add_offset, Egt}, ActorForms, Resolver};
use fnv_sim::FormId;
type Pic = (Vec<u8>, usize, usize);
fn pic(b: &[u8], level: usize) -> Option<Pic> {
    let h = fnv_dds::DdsHeader::parse(b).ok()?;
    let f = h.format().ok()?;
    let level = level.min(h.levels().max(1) as usize - 1);
    let mut at = h.data_offset();
    for l in 0..level { let (w, hh) = h.level_dims(l as _); at += f.level_size(w, hh); }
    let (w, hh) = h.level_dims(level as _);
    let d = b.get(at..at + f.level_size(w, hh))?;
    let p = match f.block_bytes() { Some(_) => fnv_dds::decode_blocks(f, w, hh, d)?, None => fnv_dds::to_rgba8(f, d)? };
    Some((p, w as usize, hh as usize))
}
fn save(name: String, p: &Pic) {
    let mut o = format!("P6 {} {} 255\n", p.1, p.2).into_bytes();
    for q in p.0.chunks_exact(4) { o.extend(&q[..3]) }
    std::fs::write(name, o).unwrap();
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&a[1]);
    let mut vfs = nvv_cook::Vfs::open(&data, &["FalloutNV.esm"]);
    let schema = fnv_esm::Schema::load_dir(std::path::Path::new(&a[2])).unwrap();
    let opened = [fnv_esm::Plugin::open(data.join("FalloutNV.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&opened).unwrap();
    let actors = ActorForms::build(&lo, &schema);
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let resolver = Resolver { actors: &actors, forms: &forms };
    for id in a[3].split(',') {
        let id = u32::from_str_radix(id, 16).unwrap();
        let ap = resolver.resolve(FormId(id), FormId(0)).ok().unwrap();
        let h = ap.parts.iter().find(|p| p.role == "head:head").unwrap();
        println!("{id:08X} {} {:?} hands {:?}", h.model, h.texture, ap.hand_texture);
        let base = pic(&vfs.read(h.texture.as_deref().unwrap()).unwrap(), 1).unwrap();
        let egt = Egt::parse(&vfs.read(&(h.model.trim_end_matches(".nif").to_string() + ".egt")).unwrap()).unwrap();
        let own = egt.offset(&ap.skin_fgts(true).unwrap_or_default(), &[]);
        let mut ours = base.clone();
        add_offset(&mut ours.0, ours.1, ours.2, &own, egt.rows, egt.columns);
        save(format!("{}{id:08X}_base.ppm", a[4]), &base);
        save(format!("{}{id:08X}_ours.ppm", a[4]), &ours);
        if let Some(b) = vfs.read(&format!("textures\\characters\\facemods\\falloutnv.esm\\{id:08x}_0.dds")).and_then(|b| pic(&b, 0)) {
            // SKIN2000.pso: base + 2 * picture - 1, the picture stretched over the face.
            let mut game = base.clone();
            for y in 0..game.2 { for x in 0..game.1 { for k in 0..3 {
                let m = b.0[((y * b.2 / game.2) * b.1 + x * b.1 / game.1) * 4 + k] as f32;
                let q = &mut game.0[(y * base.1 + x) * 4 + k];
                *q = (*q as f32 + 2.0 * m - 255.0).clamp(0.0, 255.0) as u8;
            } } }
            save(format!("{}{id:08X}_baked.ppm", a[4]), &b);
            save(format!("{}{id:08X}_game.ppm", a[4]), &game);
        }
    }
}
