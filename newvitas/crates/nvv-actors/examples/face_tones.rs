// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The colour each NPC's FaceGen values add to its face, by our rules and as the game's own baked
//! pictures have it (`textures\characters\facemods\falloutnv.esm\<id>_0.dds`): with the race's values added and without.
//! Usage: face_tones <Data dir> <NIF schema dir> <ESM schema dir>
use fnv_actor::{facegen::Egt, ActorForms, Resolver};
use fnv_sim::FormId;
fn mean(b: &[u8]) -> Option<([f32; 3], usize, usize)> {
    let h = fnv_dds::DdsHeader::parse(b).ok()?;
    let f = h.format().ok()?;
    let (w, hh) = h.level_dims(0);
    let d = b.get(h.data_offset()..h.data_offset() + f.level_size(w, hh))?;
    let p = match f.block_bytes() { Some(_) => fnv_dds::decode_blocks(f, w, hh, d)?, None => fnv_dds::to_rgba8(f, d)? };
    let mut s = [0f32; 3];
    for q in p.chunks_exact(4) { for k in 0..3 { s[k] += q[k] as f32 } }
    Some((s.map(|x| x * 4.0 / p.len() as f32), w as usize, hh as usize))
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&a[1]);
    let plugins = ["FalloutNV.esm"];
    let mut vfs = nvv_cook::Vfs::open(&data, &plugins);
    let schema = fnv_esm::Schema::load_dir(std::path::Path::new(&a[3])).unwrap();
    let opened: Vec<fnv_esm::Plugin> = plugins.iter().map(|n| fnv_esm::Plugin::open(data.join(n)).unwrap()).collect();
    let lo = fnv_esm::LoadOrder::new(&opened).unwrap();
    let actors = ActorForms::build(&lo, &schema);
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let resolver = Resolver { actors: &actors, forms: &forms };
    let mut egts = std::collections::HashMap::new();
    let (mut n, mut e_own, mut e_sum) = (0, 0.0f64, 0.0f64);
    let ids: Vec<u32> = vfs.list("textures\\characters\\facemods\\falloutnv.esm\\").iter().filter_map(|p| u32::from_str_radix(p.rsplit('\\').next()?.split('_').next()?, 16).ok()).collect();
    for id in ids {
        let Ok(ap) = resolver.resolve(FormId(id), FormId(0)) else { continue };
        let Some(h) = ap.parts.iter().find(|p| p.role == "head:head") else { continue };
        let path = h.model.trim_end_matches(".nif").to_string() + ".egt";
        let egt = egts.entry(path.clone()).or_insert_with(|| vfs.read(&path).and_then(|b| Egt::parse(&b).ok()));
        let Some(egt) = egt.as_ref() else { continue };
        let Some((m, w, _)) = vfs.read(&format!("textures\\characters\\facemods\\falloutnv.esm\\{id:08x}_0.dds")).and_then(|b| mean(&b)) else { continue };
        let of = |race: bool| { let o = egt.offset(&ap.skin_fgts(race).unwrap_or_default(), &[]); let mut s = [0f32; 3]; for p in &o { for k in 0..3 { s[k] += p[k] / o.len() as f32 } } s };
        let (own, sum) = (of(false), of(true));
        println!("{id:08X} baked {:?} own {:?} sum {:?} | {w} {}", m.map(|x| x.round()), own.map(|x| x.round()), sum.map(|x| x.round()), h.texture.clone().unwrap_or_default());
        n += 1;
        // The body's: one colour a mode, baked beside the faces.
        if let Some(e) = ap.body_egt.as_deref().map(fnv_actor::resolve::mesh_path) {
            let egt = egts.entry(e.clone()).or_insert_with(|| vfs.read(&e).and_then(|b| Egt::parse(&b).ok()));
            let baked = ["male", "female"].iter().find_map(|x| vfs.read(&format!("textures\\characters\\bodymods\\falloutnv.esm\\{id:08x}modbody{x}.dds"))).and_then(|b| mean(&b));
            if let (Some(egt), Some((m, w, h))) = (egt.as_ref(), baked) {
                let of = |race: bool| { let o = egt.offset(&ap.skin_fgts(race).unwrap_or_default(), &[]); let mut s = [0f32; 3]; for p in &o { for k in 0..3 { s[k] += p[k] / o.len() as f32 } } s };
                println!("{id:08X} body {:?} own {:?} sum {:?} | {w} {h} {e}", m.map(|x| x.round()), of(false).map(|x| x.round()), of(true).map(|x| x.round()));
            }
        }
        for k in 0..3 { let b = (m[k] - 127.5) as f64; e_own += (b - own[k] as f64).abs(); e_sum += (b - sum[k] as f64).abs() }
    }
    println!("{n} faces: off by {:.1} (own), {:.1} (with the race's) if 1:1", e_own / n as f64 / 3.0, e_sum / n as f64 / 3.0);
}
