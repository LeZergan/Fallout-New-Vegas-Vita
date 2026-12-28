// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Makes the larger levels of the textures in a packed cook (`nvv_cooked::fine`) from the game's
//! files, for the higher quality settings.
//!
//! It goes by the pack as it is: each of the game's textures whose file is larger than what the
//! pack kept is made whole again as the steps make it, and the levels over the pack's go into
//! `textures/fine.*`. Only where the pack's own levels come out the same, byte for byte: a
//! texture the cook made otherwise (another copy of the game, a step's own picture) gets none.
//! So a cook finished long ago can have them without being cooked again.

use crate::{hash_name, whole_texture, Vfs};
use nvv_cooked::gputex::{self, GpuTexture};
use nvv_cooked::{fine, texpak};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// No level is larger than this.
const MOST: u32 = 1024;

#[derive(Debug, Default)]
pub struct Stats {
    pub people: usize,
    pub world: usize,
    pub people_bytes: u64,
    pub world_bytes: u64,
    /// The game's file is larger, but the pack's texture is not made from it.
    pub other: usize,
    pub made: texpak::Made,
}

/// How many steps over a plain texture of side `plain` are worth keeping of the game's of `whole`.
/// People's all up to [`MOST`]. Of the world's one, and only where the cook wanted more than its
/// limit gave ([`nvv_cooked::wanted::MOST`]): the others are at a texel a pixel already.
pub fn steps(people: bool, plain: u32, whole: u32) -> u8 {
    let over = (whole.min(MOST) / plain.max(1)).max(1).ilog2();
    if people {
        over.min(fine::STEPS as u32) as u8
    } else {
        (plain == nvv_cooked::wanted::MOST && over > 0) as u8
    }
}

struct Made {
    people: bool,
    levels: Vec<(u64, Vec<u8>)>,
}

/// The texture `whole` made as the pack makes it, `n` levels larger, if the pack's own `t` is made
/// from it. A cut-out's (`cut`) small levels are raised in the pack (`nvv_cooked::thin`) before it is made
/// smaller, or after (an older pack made again), or not at all (an older pack).
fn as_packed(whole: &[u8], t: &GpuTexture, n: u8, cut: bool) -> Option<Vec<u8>> {
    let side = t.width.max(t.height);
    let stored = |dds: &[u8]| Some(nvv_cooked::unpack(&gputex::prepare(dds)).ok()?.into_owned());
    let larger = |whole: &[u8]| -> Option<(Vec<u8>, bool)> {
        let large = nvv_cooked::wanted::shrink(whole, side << n);
        let large = stored(large.as_deref().unwrap_or(whole))?;
        let w = GpuTexture::parse(&large).filter(|w| (w.dxt, w.width, w.height) == (t.dxt, t.width << n, t.height << n))?;
        let same = w.chain.ends_with(t.chain);
        Some((large, same))
    };
    for made in [nvv_cooked::thin::keep, nvv_cooked::thin::raised] {
        if let Some((large, true)) = cut.then(|| made(whole)).flatten().and_then(|w| larger(&w)) {
            return Some(large);
        }
    }
    let (large, same) = larger(whole)?;
    let raised = || {
        let small = nvv_cooked::wanted::shrink(whole, side)?;
        let small = stored(&nvv_cooked::thin::raised(&small)?)?;
        Some(GpuTexture::parse(&small)?.chain == t.chain)
    };
    (same || cut && raised().unwrap_or(false)).then_some(large)
}

/// The levels of the texture at `path`; None: it is no larger, or not what the pack has.
/// Of the steps those from `first` on, `most` at the most.
fn levels(vfs: &mut Vfs, plain: &[u8], path: &str, key: u64, cut: bool, first: u8, most: u8, other: &AtomicUsize) -> Option<Made> {
    let t = GpuTexture::parse(plain)?;
    let bytes = vfs.read(path)?;
    let (w, h) = fnv_dds::DdsHeader::parse(&bytes).ok()?.level_dims(0);
    let people = fine::of_people(path);
    let n = steps(people, t.width.max(t.height), w.max(h) as u32).min(most);
    if n < first {
        return None;
    }
    let (whole, _) = whole_texture(vfs, path, bytes)?;
    let stored = as_packed(&whole, &t, n, cut);
    let Some(whole) = stored.as_deref().and_then(GpuTexture::parse) else {
        other.fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let mark = fine::mark(t.chain);
    let mut at = 0;
    let mut made: Vec<(u64, Vec<u8>)> = whole
        .sizes()
        .take((n + 1 - first) as usize)
        .enumerate()
        .map(|(i, (w, h, bytes))| {
            let step = n - i as u8;
            at += bytes;
            (fine::key(key, step, people), fine::entry(t.dxt, step, w, h, mark, &whole.chain[at - bytes..at]))
        })
        .collect();
    made.reverse(); // the smaller first, as they are read
    Some(Made { people, levels: made })
}

/// Writes a pack of larger levels into `cooked`, a cook whose textures are packed: `close` the one every cook
/// has (people's first step, [`fine::CLOSE`]), else the one of the higher settings, of all that is not in the
/// first.
pub fn cook(vfs: &Vfs, cooked: &Path, close: bool) -> std::io::Result<Stats> {
    let Some(pack) = texpak::Pack::open(&cooked.join(nvv_cooked::TEXTURE_DIR)) else {
        return Err(std::io::Error::other("the textures are not packed yet"));
    };
    let order = texpak::place_order(cooked);
    let cutouts = nvv_cooked::texpak::cutouts(cooked);
    // In the order they are to lie: the world's as its cells need them, then people's by name,
    // an outfit's beside each other.
    let mut paths: Vec<(u32, u64, String)> = vfs
        .list("textures\\")
        .into_iter()
        .filter(|p| p.ends_with(".dds"))
        .filter_map(|p| {
            let key = texpak::key_of(&hash_name(&p))?;
            pack.find(key)?;
            if close && !fine::of_people(&p) {
                return None;
            }
            Some((if fine::of_people(&p) { u32::MAX } else { order.get(&key).copied().unwrap_or(u32::MAX - 1) }, key, p))
        })
        .collect();
    paths.sort_by(|a, b| (a.0, &a.2).cmp(&(b.0, &b.2)));
    let (mut stats, other) = (Stats::default(), AtomicUsize::new(0));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    // A few at a time: a gigabyte of them is not held at once.
    let mut groups = paths.chunks(threads * 8);
    let mut ready: std::vec::IntoIter<(u64, Vec<u8>)> = Vec::new().into_iter();
    let mut levels_of = |group: &[(u32, u64, String)]| -> Vec<(u64, Vec<u8>)> {
        let next = AtomicUsize::new(0);
        let made: Vec<Mutex<Option<Made>>> = group.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let mut vfs = vfs.reopen();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((_, key, path)) = group.get(i) else { break };
                        let plain = pack.find(*key).and_then(|e| pack.read_once(&[e])?.pop()).and_then(nvv_cooked::unpack_shared);
                        let first = if !close && fine::has(cooked, fine::CLOSE, fine::key(*key, 1, true)) { 2 } else { 1 };
                        let most = if close { 1 } else { fine::STEPS };
                        *made[i].lock().unwrap_or_else(|p| p.into_inner()) = plain.and_then(|p| levels(&mut vfs, &p, path, *key, cutouts.contains(key), first, most, &other));
                    }
                });
            }
        });
        let made = made.into_iter().filter_map(|m| m.into_inner().unwrap_or_else(|p| p.into_inner()));
        made.flat_map(|m| {
            let bytes = m.levels.iter().map(|l| l.1.len() as u64).sum::<u64>();
            let (n, b) = if m.people { (&mut stats.people, &mut stats.people_bytes) } else { (&mut stats.world, &mut stats.world_bytes) };
            (*n, *b) = (*n + 1, *b + bytes);
            m.levels
        })
        .collect()
    };
    let mut all = std::iter::from_fn(|| loop {
        if let Some(l) = ready.next() {
            return Some(l);
        }
        ready = levels_of(groups.next()?).into_iter();
    });
    let made = fine::write(cooked, if close { fine::CLOSE } else { fine::STEM }, &mut all)?;
    drop(all);
    stats.other = other.into_inner();
    stats.made = made;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fence's small levels are raised in the pack; its larger ones were lost with that (2026-12-26).
    #[test]
    fn a_cut_out_keeps_its_larger_levels() {
        // 128, 64, 32... of DXT3; a wire that is solid in the first level and fades after it.
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (i, v) in [(4usize, 124u32), (8, 0xa1007), (12, 128), (16, 128), (20, 128 * 128), (28, 8), (76, 32), (80, 4), (108, 0x401008)] {
            dds[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        dds[84..88].copy_from_slice(b"DXT3");
        for l in 0..8u32 {
            let a = [15u8, 9, 5, 4, 3, 2, 2, 2][l as usize];
            for k in 0..(128u32 >> l).div_ceil(4).pow(2) {
                dds.extend([a, 0, a, 0, a, 0, a, 0]);
                dds.extend([k as u8, 1, 2, 3, 4, 5, 6, 7]);
            }
        }
        let small = nvv_cooked::wanted::shrink(&dds, 64).unwrap();
        let packed = |from: &[u8]| nvv_cooked::unpack(&gputex::prepare(from)).unwrap().into_owned();
        let first = nvv_cooked::wanted::shrink(&nvv_cooked::thin::keep(&dds).expect("it fades"), 64).unwrap();
        let older = nvv_cooked::wanted::shrink(&nvv_cooked::thin::raised(&dds).expect("it fades"), 64).unwrap();
        let after = nvv_cooked::thin::raised(&small).expect("it fades here too");
        let is = |pack: &[u8], cut| as_packed(&dds, &GpuTexture::parse(&packed(pack)).unwrap(), 1, cut).is_some();
        assert!(is(&first, true) && is(&older, true) && is(&after, true) && is(&small, true));
        assert_ne!(packed(&after), packed(&small));
        assert!(!is(&after, false), "not what the pack has");
    }

    #[test]
    fn what_is_worth_keeping() {
        assert_eq!(steps(true, 256, 1024), 2);
        assert_eq!(steps(true, 256, 2048), 2, "never over 1024");
        assert_eq!((steps(true, 512, 1024), steps(true, 1024, 2048), steps(true, 256, 256)), (1, 0, 0));
        // The world: only what the cook's limit cut.
        assert_eq!((steps(false, 512, 1024), steps(false, 512, 2048), steps(false, 256, 1024), steps(false, 512, 512)), (1, 1, 0, 0));
    }
}
