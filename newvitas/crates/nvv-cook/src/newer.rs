// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Remakes the packed textures an older cooker made otherwise than this one would: those with a relief found
//! since (`relief::normal_paths`) and the cut-outs whose small levels fade, go dark or lost a drawing (`nvv_cooked::thin`). Only where the
//! pack holds just what the older way makes of the game's file, byte for byte. They are written singly beside the
//! pack: `nvv-texpak` and [`crate::fine`] have to follow. A cook not packed yet has nothing to remake.

use nvv_cooked::{gputex, gputex::GpuTexture, texpak, thin, wanted};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Debug, Default, PartialEq)]
pub struct Stats {
    pub relief: usize,
    pub thinner: usize,
    /// Made in some other way, and left.
    pub other: usize,
}

enum Was {
    AsNow,
    WithoutRelief,
    Fading,
    Other,
}

/// How the pack's texture `is` was made of the game's `file`, which this cooker makes `whole`.
fn was(is: &GpuTexture, file: &[u8], whole: &[u8], cut: bool) -> Was {
    let same = |dds: &[u8]| {
        let small = wanted::shrink(dds, is.width.max(is.height));
        let made = gputex::prepare(small.as_deref().unwrap_or(dds));
        let made = nvv_cooked::unpack(&made).ok();
        made.is_some_and(|m| GpuTexture::parse(&m).is_some_and(|m| (m.dxt, m.width, m.height) == (is.dxt, is.width, is.height) && m.chain == is.chain))
    };
    let raised = cut.then(|| thin::keep(whole)).flatten();
    if same(raised.as_deref().unwrap_or(whole)) {
        Was::AsNow
    } else if cut && ((raised.is_some() && same(whole)) || [thin::raised, thin::repainted].iter().any(|old| old(whole).is_some_and(|w| same(&w)))) {
        Was::Fading
    } else if same(file) {
        Was::WithoutRelief
    } else {
        Was::Other
    }
}

pub fn remake(vfs: &crate::Vfs, cook: &Path) -> io::Result<Stats> {
    let Some(pack) = texpak::Pack::open(&cook.join(nvv_cooked::TEXTURE_DIR)) else { return Ok(Stats::default()) };
    let cutouts = texpak::cutouts(cook);
    let paths = vfs.list("textures\\");
    let next = AtomicUsize::new(0);
    let all = Mutex::new((Stats::default(), None::<io::Error>));
    let one = |vfs: &mut crate::Vfs, path: &str| -> Option<()> {
        let name = crate::hash_name(path);
        let to = nvv_cooked::texture_path(cook, &name);
        let key = texpak::key_of(&name)?;
        let e = pack.find(key)?;
        // Another step of this cook has made it.
        if to.is_file() {
            return None;
        }
        let is = pack.read_once(&[e])?.pop().and_then(nvv_cooked::unpack_shared)?;
        let is = GpuTexture::parse(&is)?;
        let file = vfs.read(path)?.to_vec();
        let (whole, _) = crate::whole_texture(vfs, path, file.clone())?;
        let how = was(&is, &file, &whole, cutouts.contains(&key));
        let written = if matches!(how, Was::WithoutRelief | Was::Fading) { crate::over::write_whole(&to, &whole) } else { Ok(()) };
        let mut all = all.lock().unwrap_or_else(|e| e.into_inner());
        match how {
            Was::AsNow => {}
            Was::WithoutRelief => all.0.relief += 1,
            Was::Fading => all.0.thinner += 1,
            Was::Other => all.0.other += 1,
        }
        if let Err(e) = written {
            all.1.get_or_insert(io::Error::new(e.kind(), format!("{}: {e}", to.display())));
        }
        None
    };
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()).min(12) {
            s.spawn(|| {
                let mut vfs = vfs.reopen();
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    one(&mut vfs, path);
                }
            });
        }
    });
    let (stats, failed) = all.into_inner().unwrap_or_else(|e| e.into_inner());
    failed.map_or(Ok(stats), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cook_without_a_pack_has_nothing_to_remake() {
        let d = std::env::temp_dir().join(format!("nvv-newer-{}", std::process::id()));
        std::fs::create_dir_all(d.join("textures")).unwrap();
        let vfs = crate::Vfs::open(&d, &["FalloutNV.esm"]);
        assert_eq!(remake(&vfs, &d).unwrap(), Stats::default());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
