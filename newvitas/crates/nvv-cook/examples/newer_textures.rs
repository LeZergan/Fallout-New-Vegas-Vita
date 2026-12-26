// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! Remakes the packed textures an older cooker made otherwise than this one would: `newer_textures <Data> <cook>`.
//! Those with a relief found since (`relief::normal_paths`) and the cut-outs whose small levels
//! fade (`nvv_cooked::thin`). Only where the pack holds just what the older way makes of the game's file,
//! byte for byte. They are written loose beside the pack: the steps `texpak` and `finer` have to follow.
use nvv_cooked::{gputex, gputex::GpuTexture, texpak, thin, wanted};
use std::sync::atomic::{AtomicUsize, Ordering};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (data, cook) = (std::path::Path::new(&a[0]), std::path::Path::new(&a[1]));
    nvv_cooked::datapack::mount(cook);
    let vfs = nvv_cook::Vfs::open(data, &["FalloutNV.esm"]);
    let pack = texpak::Pack::open(&cook.join(nvv_cooked::TEXTURE_DIR)).expect("a packed cook");
    let cutouts = texpak::cutouts(cook);
    let paths = vfs.list("textures\\");
    let (next, relief, thinner, other) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()).min(12) {
            s.spawn(|| {
                let mut vfs = vfs.reopen();
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let name = nvv_cook::hash_name(path);
                    let Some((key, e)) = texpak::key_of(&name).and_then(|k| Some((k, pack.find(k)?))) else { continue };
                    let Some(is) = pack.read_once(&[e]).and_then(|mut v| v.pop()).and_then(nvv_cooked::unpack_shared) else { continue };
                    let Some(is) = GpuTexture::parse(&is) else { continue };
                    let Some(file) = vfs.read(path).map(|b| b.to_vec()) else { continue };
                    let Some((whole, _)) = nvv_cook::whole_texture(&mut vfs, path, file.clone()) else { continue };
                    let side = is.width.max(is.height);
                    let same = |dds: &[u8]| {
                        let small = wanted::shrink(dds, side);
                        let made = gputex::prepare(small.as_deref().unwrap_or(dds));
                        nvv_cooked::unpack(&made).ok().is_some_and(|m| GpuTexture::parse(&m).is_some_and(|m| (m.dxt, m.width, m.height) == (is.dxt, is.width, is.height) && m.chain == is.chain))
                    };
                    let raised = cutouts.contains(&key).then(|| thin::keep(&whole)).flatten();
                    if same(raised.as_deref().unwrap_or(&whole)) {
                        continue;
                    }
                    let count = if same(&whole) { &thinner } else if same(&file) { &relief } else { &other };
                    count.fetch_add(1, Ordering::Relaxed);
                    if !std::ptr::eq(count, &other) {
                        let to = nvv_cooked::texture_path(cook, &name);
                        std::fs::create_dir_all(to.parent().expect("a folder")).and_then(|_| std::fs::write(&to, &whole)).expect("written");
                    }
                }
            });
        }
    });
    println!("newer textures: {} with a relief, {} cut-outs, {} made otherwise and left", relief.into_inner(), thinner.into_inner(), other.into_inner());
}
