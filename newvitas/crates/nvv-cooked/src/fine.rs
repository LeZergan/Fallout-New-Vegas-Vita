// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The larger levels of textures that the plain pack leaves out (`textures/fine.*`).
//!
//! The Vita's own system has no room for people's clothes at more than a quarter of the game's
//! size, and most of the world at more than 512 texels; under GameOS some 100 MiB lie unused. So
//! what is over the plain pack's size is a pack of its own, a level an entry: a player who has
//! no use for it never reads it, and one who has gets it laid before the texture's plain levels
//! ([`sharper`]), after everything else is in (`nvv_render::sharper`). A surface far off is drawn from the same levels as ever; one looked at
//! closely is read by the GPU from a larger level, and under GameOS mostly from main memory, for video
//! memory is full there. What that costs a frame has not been measured on the Vita.
//!
//! An entry, packed as `codec` says: `NVFL`, the block format (u8), the step over the plain size
//! (u8: 1, 2), two zero bytes, width and height (u16), the plain chain's [`mark`] (u32); then the
//! level's blocks in the GPU's order. The mark keeps a level off a texture that is another by now
//! (a mod's in its place).

use crate::gputex::{self, GpuTexture};
use crate::texpak::{self, Entry, Pack};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub const STEM: &str = "fine";
/// People's first step up is in a pack of its own, `textures/close.*`, which every cook has: clothes at a
/// quarter of their size are a blur from a step away on the Vita's own system too.
pub const CLOSE: &str = "close";
const MAGIC: &[u8; 4] = b"NVFL";
/// The most steps over the plain size there are.
pub const STEPS: u8 = 2;

/// Steps wanted of people's textures, and of all others.
static PEOPLE: AtomicU8 = AtomicU8::new(0);
static WORLD: AtomicU8 = AtomicU8::new(0);

/// How many steps over the plain size textures are read at from now on.
pub fn want(people: u8, world: u8) {
    PEOPLE.store(people.min(STEPS), Ordering::Relaxed);
    WORLD.store(world.min(STEPS), Ordering::Relaxed);
}

pub fn wanted() -> (u8, u8) {
    (PEOPLE.load(Ordering::Relaxed), WORLD.load(Ordering::Relaxed))
}

/// Whose picture a texture is, by its path in the game: people's (what walks, and what it wears).
pub fn of_people(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [r"\characters\", r"\armor\", r"\clothes\", r"\creatures\", r"\facemods\"].iter().any(|d| p.contains(d))
}

/// The key of step `step` of the texture `key`.
pub fn key(key: u64, step: u8, people: bool) -> u64 {
    key ^ ((step as u64) << 1 | people as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// What a plain chain is known by: some of its words, all over it.
pub fn mark(chain: &[u8]) -> u32 {
    let words = chain.len() / 8;
    let step = (words / 64).max(1);
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ chain.len() as u64;
    for w in chain.chunks_exact(8).step_by(step) {
        h = (h ^ u64::from_le_bytes(w.try_into().unwrap())).wrapping_mul(0x0100_0000_01b3);
        h ^= h >> 29;
    }
    (h ^ h >> 32) as u32
}

/// One level for the pack: `blocks` in the GPU's order.
pub fn entry(dxt: u8, step: u8, w: u32, h: u32, mark: u32, blocks: &[u8]) -> Vec<u8> {
    let mut raw = MAGIC.to_vec();
    raw.extend_from_slice(&[dxt, step, 0, 0]);
    raw.extend_from_slice(&(w as u16).to_le_bytes());
    raw.extend_from_slice(&(h as u16).to_le_bytes());
    raw.extend_from_slice(&mark.to_le_bytes());
    raw.extend_from_slice(blocks);
    let packed = crate::codec::pack_runs(&raw, &[(gputex::HEADER, 0), (blocks.len(), if dxt == 1 { 8 } else { 16 })]);
    if packed.len() + packed.len() / 16 < raw.len() { packed } else { raw }
}

/// The two packs of a cooked folder ([`CLOSE`], [`STEM`]), opened once.
type Both = [Option<Arc<Pack>>; 2];

fn packs(cooked: &Path) -> Both {
    static OPEN: RwLock<Option<(PathBuf, u64, Both)>> = RwLock::new(None);
    static OPENING: Mutex<()> = Mutex::new(());
    let known = || OPEN.read().unwrap_or_else(|p| p.into_inner()).as_ref().filter(|(d, s, _)| d == cooked && *s == crate::files::stamp()).map(|o| o.2.clone());
    if let Some(p) = known() {
        return p;
    }
    let _one = OPENING.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(p) = known() {
        return p;
    }
    let p = [CLOSE, STEM].map(|s| Pack::open_stem(&cooked.join(crate::TEXTURE_DIR), s, false).map(Arc::new));
    *OPEN.write().unwrap_or_else(|p| p.into_inner()) = Some((cooked.to_path_buf(), crate::files::stamp(), p.clone()));
    p
}

/// How many levels the folder's packs have; None without any.
pub fn len(cooked: &Path) -> Option<usize> {
    packs(cooked).iter().flatten().map(|p| p.len()).reduce(|a, b| a + b)
}

/// Whether the pack `stem` of the folder has the level `key`.
pub fn has(cooked: &Path, stem: &str, key: u64) -> bool {
    packs(cooked)[usize::from(stem == STEM)].as_ref().is_some_and(|p| p.find(key).is_some())
}

fn unpacked(b: Arc<Vec<u8>>) -> Option<Vec<u8>> {
    crate::unpack_shared(b).filter(|b| b.get(..4) == Some(MAGIC) && b.len() > gputex::HEADER)
}

/// How many steps over its plain size the texture `name` is wanted at now and has (read from the pack's
/// index alone).
pub fn steps(cooked: &Path, name: &str) -> u8 {
    let (people, world) = wanted();
    let Some(k) = texpak::key_of(name) else { return 0 };
    entries(&packs(cooked), k, people, world).len() as u8
}

/// As [`steps`], of people's textures one looks at from a step away: as many as there are, where
/// larger ones are wanted at all.
pub fn steps_close(cooked: &Path, name: &str) -> u8 {
    let (people, world) = wanted();
    let Some(k) = texpak::key_of(name).filter(|_| people > 0) else { return 0 };
    entries(&packs(cooked), k, STEPS, world).len() as u8
}

/// The texture `name` with its larger levels up to `most`, whatever is wanted of others
/// ([`steps_close`]).
pub fn sharper_close(cooked: &Path, name: &str, most: u8) -> Option<Vec<u8>> {
    larger(cooked, name, &crate::read_plain_texture(cooked, name)?, most, wanted().1.min(most))
}

/// The texture `name` with its larger levels, at most `most` of those wanted now, laid before the plain
/// ones; None where there are none or anything is not as it should be.
pub fn sharper(cooked: &Path, name: &str, most: u8) -> Option<Vec<u8>> {
    let (people, world) = wanted();
    larger(cooked, name, &crate::read_plain_texture(cooked, name)?, people.min(most), world.min(most))
}

/// Each step's level and the pack it is in.
fn entries(packs: &Both, k: u64, people: u8, world: u8) -> Vec<(usize, Entry)> {
    let of = |step: u8| -> Option<(usize, Entry)> {
        let mut whose = [(true, people), (false, world)].into_iter().filter(|(_, most)| step <= *most);
        whose.find_map(|(who, _)| packs.iter().enumerate().find_map(|(i, p)| Some((i, p.as_ref()?.find(key(k, step, who))?))))
    };
    (1..=STEPS).map_while(of).collect()
}

fn larger(cooked: &Path, name: &str, plain: &[u8], people: u8, world: u8) -> Option<Vec<u8>> {
    let t = GpuTexture::parse(plain).filter(|t| t.extra == 0)?;
    let packs = packs(cooked);
    let entries = entries(&packs, texpak::key_of(name)?, people, world);
    if entries.is_empty() {
        return None;
    }
    // They lie beside each other, the smaller first: one read. Not kept: they are the largest
    // files there are, and stay on the GPU.
    let one = entries.windows(2).all(|e| e[0].0 == e[1].0 && e[0].1.part == e[1].1.part && e[0].1.offset + e[0].1.len == e[1].1.offset);
    let read = if one {
        packs[entries[0].0].as_ref()?.read_once(&entries.iter().map(|e| e.1).collect::<Vec<_>>())?
    } else {
        entries.iter().map_while(|(i, e)| packs[*i].as_ref()?.read_once(&[*e])?.pop()).collect()
    };
    let mark = mark(t.chain);
    let block = t.block_bytes();
    let mut levels: Vec<Vec<u8>> = Vec::new();
    for (i, b) in read.into_iter().enumerate() {
        let Some(b) = unpacked(b) else { break };
        let step = i as u32 + 1;
        let (w, h) = (t.width << step, t.height << step);
        let side = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u32;
        let size = gputex::blocks(w, h).0 as usize * gputex::blocks(w, h).1 as usize * block;
        if b[4] != t.dxt || b[5] as u32 != step || (side(8), side(10)) != (w, h) || b[12..16] != mark.to_le_bytes() || b.len() != gputex::HEADER + size {
            break;
        }
        levels.push(b);
    }
    let n = levels.len() as u32;
    if n == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(plain.len() + levels.iter().map(|l| l.len()).sum::<usize>());
    out.extend_from_slice(gputex::MAGIC);
    out.extend_from_slice(&[t.dxt, (t.levels + n) as u8, n as u8, 0]);
    out.extend_from_slice(&((t.width << n) as u16).to_le_bytes());
    out.extend_from_slice(&((t.height << n) as u16).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    for l in levels.iter().rev() {
        out.extend_from_slice(&l[gputex::HEADER..]);
    }
    out.extend_from_slice(t.chain);
    Some(out)
}

/// Writes the pack `stem` anew from `levels` ((key, bytes) in the order they are to lie).
pub fn write(cooked: &Path, stem: &str, levels: &mut dyn Iterator<Item = (u64, Vec<u8>)>) -> std::io::Result<texpak::Made> {
    texpak::write_new(&cooked.join(crate::TEXTURE_DIR), stem, levels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dds(side: u32) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..4].copy_from_slice(b"DDS ");
        let levels = gputex::full_chain(side, side);
        for (i, v) in [(12usize, side), (16, side), (28, levels)] {
            b[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[84..88].copy_from_slice(b"DXT1");
        let mut x = 1u32;
        for l in 0..levels {
            let n = ((side >> l).max(1)).div_ceil(4).pow(2) * 8;
            b.extend((0..n).map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            }));
        }
        b
    }

    #[test]
    fn a_texture_grows_back_to_what_it_was_and_another_is_left_alone() {
        let d = std::env::temp_dir().join(format!("nvv_fine_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(crate::TEXTURE_DIR)).unwrap();
        let whole = crate::unpack(&gputex::prepare(&dds(256))).unwrap().into_owned();
        let plain = crate::unpack(&gputex::prepare(&crate::wanted::shrink(&dds(256), 64).unwrap())).unwrap().into_owned();
        let (w, p) = (GpuTexture::parse(&whole).unwrap(), GpuTexture::parse(&plain).unwrap());
        let m = mark(p.chain);
        let level = |step: u8, at: usize, n: usize| entry(1, step, 64 << step, 64 << step, m, &w.chain[at..at + n]);
        let (big, half) = (64 * 64 * 8, 32 * 32 * 8);
        let name = "00000000000000aa.dds";
        // The first step in the pack every cook has, the second in the larger one.
        write(&d, CLOSE, &mut vec![(key(0xaa, 1, true), level(1, big, half))].into_iter()).unwrap();
        write(&d, STEM, &mut vec![(key(0xaa, 2, true), level(2, 0, big))].into_iter()).unwrap();
        assert_eq!(len(&d), Some(2));
        assert!(has(&d, CLOSE, key(0xaa, 1, true)) && !has(&d, STEM, key(0xaa, 1, true)));
        let grown = |people, world| larger(&d, name, &plain, people, world);
        let two = grown(2, 0).unwrap();
        let t = GpuTexture::parse(&two).unwrap();
        assert_eq!((t.width, t.levels, t.extra), (256, 9, 2));
        assert_eq!(t.chain, w.chain);
        let one = grown(1, 0).unwrap();
        let t = GpuTexture::parse(&one).unwrap();
        assert_eq!((t.width, t.extra, t.chain), (128, 1, &w.chain[big..]));
        // Without the room for it: the plain one again.
        assert_eq!(t.without_extra(1).unwrap().chain, p.chain);
        assert!(grown(0, 2).is_none(), "people's only");
        // A mod's texture of that name is not given the old one's levels.
        let mut other = plain.clone();
        *other.get_mut(gputex::HEADER).unwrap() ^= 1;
        assert!(larger(&d, name, &other, 2, 2).is_none());
        assert!(larger(&d, "00000000000000ab.dds", &plain, 2, 2).is_none() && larger(&d, name, &two, 2, 2).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn whose_a_texture_is() {
        assert!(of_people(r"textures\armor\leatherarmor\m\Outfit.dds") && of_people(r"textures\characters\male\upperbodymale.dds") && of_people(r"textures\creatures\gecko\gecko.dds"));
        assert!(!of_people(r"textures\architecture\goodsprings\wall.dds") && !of_people(r"textures\weapons\1handpistol\9mm.dds"));
    }
}
