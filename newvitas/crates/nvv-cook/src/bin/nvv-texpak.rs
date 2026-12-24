//! nvv-texpak: packs the cooked textures (`cooked/textures/xx/<hash>.dds`) into
//! `cooked/textures/textures.000`, `.001`, ... and `textures.idx` (`nvv_cooked::texpak`), so
//! the Vita reads a cell's textures from a few open files instead of opening each one.
//! They are stored for its GPU on the way (`nvv_cooked::gputex`).
//! Also packs the cells, collision and navmeshes into `cooked/world/` (`nvv_cooked::worldpak`)
//! and `actors/{models,anims,parts}` into `cooked/packs/`.
//! Existing pack entries are merged with any new/updated loose files; packed loose hash
//! files are deleted once verified unless `--keep-loose` is passed.
//! The actor models get their levels of detail here (`nvv_cook::people`), those packed before
//! too: `--people` does only that, which brings an older cook up to date in about a minute.
//!
//! `--world-only` packs the world files alone (a recook of the collision, `nvv-cook
//! --only-collision`, into a cook whose textures are packed already).
//!
//! After the world files it finds which surfaces lie on others (`nvv_cooked::lying`); `--lying`
//! does only that.
//!
//! Usage: nvv-texpak [--keep-loose] [--people] [--world-only] [--lying] <cooked dir>

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keep_loose = args.iter().any(|a| a == "--keep-loose");
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-texpak [--keep-loose] [--people] [--world-only] [--lying] <cooked dir>");
        std::process::exit(2);
    };
    let cooked = std::path::Path::new(dir);
    let clean_loose = !keep_loose;
    if args.iter().any(|a| a == "--world-only") {
        world_only(cooked, clean_loose);
        lying(cooked);
        return;
    }
    if args.iter().any(|a| a == "--lying") {
        lying(cooked);
        return;
    }
    if !args.iter().any(|a| a == "--people") {
        world_and_textures(cooked, clean_loose);
        lying(cooked);
    }
    people(cooked, clean_loose);
}

/// What lies on what in the packed cells, for the renderer to keep apart.
fn lying(cooked: &std::path::Path) {
    let t = std::time::Instant::now();
    match nvv_cooked::lying::write(cooked) {
        Ok((cells, batches)) => println!("lying: {batches} surfaces in {cells} cells lie on others, in {:.1} s", t.elapsed().as_secs_f32()),
        Err(e) => {
            eprintln!("nvv-texpak: {}: {e}", nvv_cooked::lying::FILE);
            std::process::exit(1);
        }
    }
}

fn world_only(cooked: &std::path::Path, clean_loose: bool) {
    let t = std::time::Instant::now();
    match nvv_cooked::worldpak::write(cooked, clean_loose) {
        Ok(m) => println!("world: {} files, {:.1} MiB in {} parts ({} written), in {:.1} s", m.textures, m.bytes as f64 / 1048576.0, m.parts, m.written, t.elapsed().as_secs_f32()),
        Err(e) => {
            eprintln!("nvv-texpak: world: {e}");
            std::process::exit(1);
        }
    }
}

fn world_and_textures(cooked: &std::path::Path, clean_loose: bool) {
    // The world first: the textures go in the order its cells need them.
    let t = std::time::Instant::now();
    match nvv_cooked::worldpak::write(cooked, clean_loose) {
        Ok(m) => println!(
            "world: {} files, {:.1} MiB in {} parts ({} written, {} loose cleaned), in {:.1} s",
            m.textures,
            m.bytes as f64 / 1048576.0,
            m.parts,
            m.written,
            m.cleaned,
            t.elapsed().as_secs_f32()
        ),
        Err(e) => {
            eprintln!("nvv-texpak: world: {e}");
            std::process::exit(1);
        }
    }
    let t = std::time::Instant::now();
    match nvv_cooked::texpak::write_clean(cooked, clean_loose) {
        Ok(m) => println!(
            "textures: {} files, {:.1} MiB in {} parts of up to 32 MiB ({} written, {} loose cleaned), in {:.1} s",
            m.textures,
            m.bytes as f64 / 1048576.0,
            m.parts,
            m.written,
            m.cleaned,
            t.elapsed().as_secs_f32()
        ),
        Err(e) => {
            eprintln!("nvv-texpak: {e}");
            std::process::exit(1);
        }
    }
}

fn people(cooked: &std::path::Path, clean_loose: bool) {
    let faces = nvv_cook::people::faces(&std::fs::read_to_string(cooked.join(nvv_cooked::actors::ACTOR_DIR).join("faces.txt")).unwrap_or_default());
    // The actor folders of thousands of small files (`nvv_cooked::texpak::read_actor_file`).
    for sub in nvv_cooked::texpak::ACTOR_FOLDERS {
        let t = std::time::Instant::now();
        let src = cooked.join(nvv_cooked::actors::ACTOR_DIR).join(sub);
        let out = cooked.join(nvv_cooked::texpak::PACK_DIR);
        let levels = |key: u64, b: &[u8]| nvv_cook::people::with_levels(b, faces.get(&key).map_or(&[], Vec::as_slice));
        match nvv_cooked::texpak::write_folder_as(&src, &out, sub, clean_loose, if sub == "models" { Some(&levels) } else { None }) {
            Ok(m) => println!(
                "actors/{sub}: {} files, {:.1} MiB in {} parts ({} written, {} loose cleaned), in {:.1} s",
                m.textures,
                m.bytes as f64 / 1048576.0,
                m.parts,
                m.written,
                m.cleaned,
                t.elapsed().as_secs_f32()
            ),
            Err(e) => {
                eprintln!("nvv-texpak: actors/{sub}: {e}");
                std::process::exit(1);
            }
        }
    }
}
