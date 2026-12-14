//! How large each texture is kept.
//!
//! The same texture is used by many steps of a cook, each with its own need: a wall seen from
//! a step away wants more texels than a bottle. So the steps write textures whole, each notes
//! the longer side it wants (`textures/wanted.txt`: a line a texture, its 16 hex digits and the
//! side), and `nvv-texpak` keeps the largest level no one wants more than. A texture not in
//! the list stays as it was written.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn list(cooked: &Path) -> PathBuf {
    cooked.join(crate::TEXTURE_DIR).join("wanted.txt")
}

/// The largest side a texture is kept at.
pub const MOST: u32 = 512;
/// And the smallest one asked for.
const LEAST: u32 = 64;

/// Pixels of the Vita's screen a world unit takes up from as near as the player usually gets
/// to a surface (about 130 units: 628 pixels high at distance 1).
const PIXELS_PER_UNIT: f32 = 4.8;

/// The side that gives about one texel a pixel where a texture repeats every `length` units.
pub fn side_for(length: f32) -> u32 {
    let texels = (length * PIXELS_PER_UNIT).clamp(LEAST as f32, MOST as f32);
    1 << texels.log2().round() as u32
}

/// Adds what one step wants to the list.
pub fn add(cooked: &Path, wanted: &HashMap<String, u32>) -> io::Result<()> {
    if wanted.is_empty() {
        return Ok(());
    }
    let mut lines: Vec<String> = wanted.iter().map(|(n, s)| format!("{} {s}\n", n.trim_end_matches(".dds"))).collect();
    lines.sort();
    std::fs::create_dir_all(cooked.join(crate::TEXTURE_DIR))?;
    // In one write: steps run beside each other.
    std::fs::OpenOptions::new().create(true).append(true).open(list(cooked))?.write_all(lines.concat().as_bytes())
}

/// What all steps want, by texture key.
pub fn read(cooked: &Path) -> HashMap<u64, u32> {
    let mut all: HashMap<u64, u32> = HashMap::new();
    for l in std::fs::read_to_string(list(cooked)).unwrap_or_default().lines() {
        if let Some((k, s)) = l.split_once(' ').and_then(|(k, s)| Some((u64::from_str_radix(k, 16).ok()?, s.parse::<u32>().ok()?))) {
            let w = all.entry(k).or_default();
            *w = s.max(*w);
        }
    }
    all
}

/// A DDS file without the levels whose longer side is over `side` (it keeps its smallest one).
pub fn shrink(dds: &[u8], side: u32) -> Option<Vec<u8>> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(dds.get(i..i + 4)?.try_into().ok()?));
    if dds.get(..4)? != b"DDS " {
        return None;
    }
    let (h, w, levels) = (u32_at(12)?, u32_at(16)?, u32_at(28)?.max(1));
    let block = match dds.get(84..88)? {
        b"DXT1" => 8usize,
        b"DXT3" | b"DXT5" => 16,
        _ => return None,
    };
    let dims = |l: u32| ((w >> l).max(1), (h >> l).max(1));
    let size = |l: u32| dims(l).0.div_ceil(4) as usize * dims(l).1.div_ceil(4) as usize * block;
    let skip = (0..levels - 1).take_while(|&l| dims(l).0.max(dims(l).1) > side).count() as u32;
    if skip == 0 {
        return None;
    }
    let from: usize = 128 + (0..skip).map(size).sum::<usize>();
    let mut out = dds[..128].to_vec();
    for (at, v) in [(12, dims(skip).1), (16, dims(skip).0), (20, size(skip) as u32), (28, levels - skip)] {
        out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(dds.get(from..)?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_wants_more_than_a_bottle() {
        assert_eq!((side_for(256.0), side_for(100.0), side_for(20.0), side_for(1.0)), (512, 512, 128, 64));
    }

    #[test]
    fn the_largest_wish_counts() {
        let dir = std::env::temp_dir().join(format!("nvv_wanted_{}", std::process::id()));
        let one = |n: &str, s| HashMap::from([(n.to_string(), s)]);
        add(&dir, &one("4b34c6a9d087f701.dds", 256)).unwrap();
        add(&dir, &one("4b34c6a9d087f701.dds", 512)).unwrap();
        add(&dir, &one("00000000000000aa.dds", 64)).unwrap();
        add(&dir, &one("4b34c6a9d087f701.dds", 128)).unwrap();
        assert_eq!(read(&dir), HashMap::from([(0x4b34_c6a9_d087_f701, 512), (0xaa, 64)]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn levels_over_the_wanted_side_go() {
        let mut b = vec![0u8; 128];
        b[..4].copy_from_slice(b"DDS ");
        for (i, v) in [(12usize, 64u32), (16, 128), (28, 8)] {
            b[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[84..88].copy_from_slice(b"DXT1");
        let sizes = [32 * 16, 16 * 8, 8 * 4, 4 * 2, 2, 1, 1, 1].map(|n| n * 8);
        for (l, n) in sizes.iter().enumerate() {
            b.extend(std::iter::repeat_n(l as u8, *n));
        }
        assert!(shrink(&b, 128).is_none());
        let s = shrink(&b, 32).unwrap();
        assert_eq!((s[12], s[16], s[28]), (16, 32, 6));
        assert_eq!(s[128..], b[128 + sizes[0] + sizes[1]..]);
        // What is left is a whole chain, so the GPU takes it as it is.
        assert!(crate::gputex::GpuTexture::parse(&crate::unpack(&crate::gputex::prepare(&s)).unwrap()).is_some());
        assert!(shrink(&b, 0).is_some_and(|s| s.len() == 128 + 8));
    }
}
