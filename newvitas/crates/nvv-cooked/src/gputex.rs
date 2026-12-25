//! Textures as the Vita's GPU takes them.
//!
//! A DXT texture's mip chain had to be put into the GPU's order (swizzled) on the Vita, on the
//! one thread that may call GL, while the player walked. `nvv-texpak` does it now: a packed
//! texture is the chain itself, and loading it is one copy. It is packed as `codec` says when
//! that saves enough to be worth undoing (on the thread that reads).
//!
//! Format (little endian): `NVT1`, the block format (u8: 1, 3 or 5 for DXT1, 3, 5), the level
//! count (u8), how many of the largest are over the plain size (u8, `fine`; none in a pack), a zero
//! byte, width and height (u16), four zero bytes; then the levels, the
//! largest first, each `ceil(w/4) * ceil(h/4)` blocks in swizzled order. Only whole chains of
//! power-of-two textures are stored so; others stay DDS files.

use std::borrow::Cow;

pub const MAGIC: &[u8; 4] = b"NVT1";
pub const HEADER: usize = 16;

/// Copies `bw`x`bh` blocks of `block` bytes from row-major `src` into swizzled `dst`, as
/// vitaGL's `SwizzleTexData64Bpp/128Bpp` order them: x bits on the odd positions, y bits on
/// the even ones, inside a square tile as wide as the smaller side. Both block counts must be
/// powers of two.
pub fn swizzle_blocks(dst: &mut [u8], src: &[u8], bw: u32, bh: u32, block: usize) {
    places(bw, bh, |row, tile| {
        let (d, s) = (tile * block, row * block);
        dst[d..d + block].copy_from_slice(&src[s..s + block]);
    });
}

/// Undoes [`swizzle_blocks`].
pub fn unswizzle_blocks(dst: &mut [u8], src: &[u8], bw: u32, bh: u32, block: usize) {
    places(bw, bh, |row, tile| {
        let (d, s) = (row * block, tile * block);
        dst[d..d + block].copy_from_slice(&src[s..s + block]);
    });
}

/// Calls `f` with every block's place in rows and its swizzled place.
fn places(bw: u32, bh: u32, mut f: impl FnMut(usize, usize)) {
    let tile = bw.min(bh).max(1);
    let low = tile * tile - 1;
    let xmask: u32 = 0xAAAA_AAAA | !low;
    let ymask: u32 = 0x5555_5555 | !low;
    let mut yt: u32 = 0;
    for y in 0..bh {
        let mut xt: u32 = 0;
        for x in 0..bw {
            f((y * bw + x) as usize, xt.wrapping_add(yt) as usize);
            xt = xt.wrapping_sub(xmask) & xmask;
        }
        yt = yt.wrapping_sub(ymask) & ymask;
    }
}

/// Block grid of one level.
pub fn blocks(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(4).max(1), h.div_ceil(4).max(1))
}

/// A stored texture.
#[derive(Clone, Copy, Debug)]
pub struct GpuTexture<'a> {
    /// 1, 3 or 5.
    pub dxt: u8,
    pub levels: u32,
    /// How many of the largest levels are over the plain size (`crate::fine`).
    pub extra: u32,
    pub width: u32,
    pub height: u32,
    pub chain: &'a [u8],
}

impl<'a> GpuTexture<'a> {
    /// The texture in `bytes` (unpacked); None for another file.
    pub fn parse(bytes: &'a [u8]) -> Option<GpuTexture<'a>> {
        if bytes.len() < HEADER || &bytes[..4] != MAGIC {
            return None;
        }
        let side = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as u32;
        let t = GpuTexture { dxt: bytes[4], levels: bytes[5] as u32, extra: bytes[6] as u32, width: side(8), height: side(10), chain: &bytes[HEADER..] };
        let sound = matches!(t.dxt, 1 | 3 | 5) && t.width.is_power_of_two() && t.height.is_power_of_two() && t.levels == full_chain(t.width, t.height) && t.extra < t.levels;
        (sound && t.sizes().map(|s| s.2).sum::<usize>() == t.chain.len()).then_some(t)
    }

    pub fn block_bytes(&self) -> usize {
        if self.dxt == 1 { 8 } else { 16 }
    }

    /// Each level's width, height and bytes.
    pub fn sizes(&self) -> impl Iterator<Item = (u32, u32, usize)> {
        let (w, h, block) = (self.width, self.height, self.block_bytes());
        (0..self.levels).map(move |l| {
            let (w, h) = ((w >> l).max(1), (h >> l).max(1));
            let (bw, bh) = blocks(w, h);
            (w, h, bw as usize * bh as usize * block)
        })
    }

    /// The texture without `n` of the levels over its plain size; None when it has not as many.
    pub fn without_extra(&self, n: u32) -> Option<GpuTexture<'a>> {
        if n > self.extra {
            return None;
        }
        let at: usize = self.sizes().take(n as usize).map(|s| s.2).sum();
        let side = |v: u32| (v >> n).max(1);
        Some(GpuTexture { levels: self.levels - n, extra: self.extra - n, width: side(self.width), height: side(self.height), chain: &self.chain[at..], ..*self })
    }

    /// The largest of the texture that is no more than `bytes`; the plain one when none is.
    pub fn within(&self, bytes: usize) -> GpuTexture<'a> {
        (0..=self.extra).filter_map(|n| self.without_extra(n)).find(|t| t.chain.len() <= bytes || t.extra == 0).unwrap_or(*self)
    }

    /// The levels with their blocks in rows, as desktop GL takes them.
    pub fn rows(&self) -> Vec<(u32, u32, Vec<u8>)> {
        let mut at = 0;
        self.sizes()
            .map(|(w, h, n)| {
                let (bw, bh) = blocks(w, h);
                let mut out = vec![0; n];
                unswizzle_blocks(&mut out, &self.chain[at..at + n], bw, bh, self.block_bytes());
                at += n;
                (w, h, out)
            })
            .collect()
    }
}

/// The levels of a whole mip chain.
pub fn full_chain(w: u32, h: u32) -> u32 {
    32 - w.max(h).max(1).leading_zeros()
}

/// A DDS file as it goes into the pack: stored for the GPU when it can be, else unchanged.
pub fn prepare(dds: &[u8]) -> Cow<'_, [u8]> {
    let Some(raw) = convert(dds) else { return Cow::Borrowed(dds) };
    let block = if raw[4] == 1 { 8 } else { 16 };
    let packed = crate::codec::pack_runs(&raw, &[(HEADER, 0), (raw.len() - HEADER, block)]);
    // Reading a sixteenth less is not worth unpacking.
    Cow::Owned(if packed.len() + packed.len() / 16 < raw.len() { packed } else { raw })
}

/// The stored form of a DXT file with a whole mip chain and power-of-two sides.
fn convert(dds: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(dds.get(i..i + 4)?.try_into().ok()?));
    if dds.get(..4)? != b"DDS " {
        return None;
    }
    let (h, w, mips, fourcc, caps2) = (u32_at(12)?, u32_at(16)?, u32_at(28)?, dds.get(84..88)?, u32_at(112)?);
    let dxt = match fourcc {
        b"DXT1" => 1u8,
        b"DXT3" => 3,
        b"DXT5" => 5,
        _ => return None,
    };
    // No cube maps or volumes.
    if caps2 != 0 || !w.is_power_of_two() || !h.is_power_of_two() || w > 4096 || h > 4096 || mips != full_chain(w, h) {
        return None;
    }
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&[dxt, mips as u8, 0, 0]);
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    let block = if dxt == 1 { 8 } else { 16 };
    let mut at = 128;
    for l in 0..mips {
        let (bw, bh) = blocks((w >> l).max(1), (h >> l).max(1));
        let n = bw as usize * bh as usize * block;
        let to = out.len();
        out.resize(to + n, 0);
        swizzle_blocks(&mut out[to..], dds.get(at..at + n)?, bw, bh, block);
        at += n;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dds(w: u32, h: u32, mips: u32, dxt: &[u8; 4]) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..4].copy_from_slice(b"DDS ");
        for (i, v) in [(12, h), (16, w), (28, mips)] {
            b[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[84..88].copy_from_slice(dxt);
        let block = if dxt == b"DXT1" { 8 } else { 16 };
        for l in 0..mips {
            let (bw, bh) = blocks((w >> l).max(1), (h >> l).max(1));
            b.extend((0..bw * bh * block).map(|i| (i * 7 + l) as u8));
        }
        b
    }

    #[test]
    fn a_stored_texture_has_the_files_levels() {
        for (w, h, f) in [(64, 64, b"DXT1"), (128, 32, b"DXT5"), (8, 256, b"DXT3"), (1, 1, b"DXT1")] {
            let mips = full_chain(w, h);
            let file = dds(w, h, mips, f);
            let stored = prepare(&file);
            let stored = crate::unpack(&stored).unwrap();
            let t = GpuTexture::parse(&stored).unwrap();
            assert_eq!((t.width, t.height, t.levels), (w, h, mips));
            let back: Vec<u8> = t.rows().into_iter().flat_map(|l| l.2).collect();
            assert_eq!(back, file[128..]);
        }
    }

    #[test]
    fn other_files_stay_as_they_are() {
        for file in [dds(64, 64, 1, b"DXT1"), dds(48, 64, 7, b"DXT1"), dds(64, 64, 7, b"ATI2"), b"not a texture".to_vec()] {
            assert_eq!(prepare(&file), file);
            assert!(GpuTexture::parse(&file).is_none());
        }
        let file = dds(64, 64, 7, b"DXT1");
        let short = &file[..file.len() - 1];
        assert_eq!(prepare(short), short);
    }
}
