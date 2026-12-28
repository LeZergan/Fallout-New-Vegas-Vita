//! DXT textures with their whole mip chain on the Vita, without vitaGL's per-level path.
//!
//! vitaGL grows a compressed texture's storage with `sceClibMspaceRealloc` for every mip level
//! above 0, and that copy ran past the end of the VRAM pool on the user's Vita (two core dumps).
//! Instead the chain is built here in one allocation and handed to vitaGL as it is:
//! - each level's 4×4 blocks are reordered into the GPU's swizzled (Morton) order, the same
//!   ordering vitaGL's `SwizzleTexData64Bpp/128Bpp` produce (x bits on the odd positions,
//!   y bits on the even ones, inside a square tile as wide as the smaller side);
//! - levels follow each other with no padding, each `ceil(w/4)·ceil(h/4)` blocks (vitaGL's
//!   `gpu_get_compressed_mip_offset`);
//! - `vglForceAllocAligned(.., for_gpu)` allocates it in vitaGL's GPU pools and
//!   `vglSetupTexture(GL_TEXTURE_2D, data, format, SWIZZLED, w, h, levels)` installs it.

pub use nvv_cooked::gputex::{blocks, swizzle_blocks};

/// Builds the swizzled chain of `levels` (each: width, height, row-major block data).
/// None when a level's size does not match its dimensions or a block grid is not a power of two.
pub fn build_chain(levels: &[(u32, u32, &[u8])], block: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for &(w, h, data) in levels {
        let (bw, bh) = blocks(w, h);
        if !bw.is_power_of_two() || !bh.is_power_of_two() {
            return None;
        }
        let size = bw as usize * bh as usize * block;
        if data.len() < size {
            return None;
        }
        let at = out.len();
        out.resize(at + size, 0);
        swizzle_blocks(&mut out[at..], &data[..size], bw, bh, block);
    }
    Some(out)
}

#[cfg(target_os = "vita")]
mod ffi {
    use core::ffi::{c_int, c_uint, c_void};
    extern "C" {
        pub fn vglForceAllocAligned(alignment: c_uint, size: c_uint, for_gpu: u8) -> *mut c_void;
        pub fn vgl_memalign(alignment: usize, size: usize, pool: c_uint) -> *mut c_void;
        pub fn vglFree(at: *mut c_void);
        pub fn vglSetupTexture(target: c_uint, data: *mut c_void, format: c_uint, ty: c_uint, w: c_int, h: c_int, mips: c_int);
    }
}

pub const GXM_UBC1_ABGR: u32 = 0x8500_0000;
pub const GXM_UBC2_ABGR: u32 = 0x8600_0000;
pub const GXM_UBC3_ABGR: u32 = 0x8700_0000;
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
const GXM_TEXTURE_SWIZZLED: u32 = 0;
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
const GL_TEXTURE_2D: u32 = 0x0DE1;

/// Whether the GPU has room for so many bytes: asked before a level is given to vitaGL its own
/// way, which writes to address 0 when there is none.
#[cfg(target_os = "vita")]
pub fn fits(bytes: usize) -> bool {
    unsafe {
        let ptr = ffi::vglForceAllocAligned(256, bytes as u32, 1);
        if !ptr.is_null() {
            ffi::vglFree(ptr);
        }
        !ptr.is_null()
    }
}

#[cfg(not(target_os = "vita"))]
pub fn fits(_bytes: usize) -> bool {
    true
}

/// Installs a built chain into the texture bound to GL_TEXTURE_2D. Set its min filter (with
/// mipmaps) before calling: vitaGL keeps the descriptor's mip count only when mipmapping is on.
#[cfg(target_os = "vita")]
pub fn install(chain: &[u8], format: u32, w: u32, h: u32, levels: u32) -> bool {
    unsafe {
        let ptr = ffi::vglForceAllocAligned(256, chain.len() as u32, 1);
        if ptr.is_null() {
            return false;
        }
        core::ptr::copy_nonoverlapping(chain.as_ptr(), ptr.cast::<u8>(), chain.len());
        ffi::vglSetupTexture(GL_TEXTURE_2D, ptr, format, GXM_TEXTURE_SWIZZLED, w as i32, h as i32, levels as i32);
    }
    true
}

#[cfg(not(target_os = "vita"))]
pub fn install(_chain: &[u8], _format: u32, _w: u32, _h: u32, _levels: u32) -> bool {
    false // desktop GL takes the levels one by one
}

/// A chain on its way to the GPU in pieces, for one too long to copy in a frame that is played.
pub struct Pour {
    #[cfg(target_os = "vita")]
    at: *mut u8,
    len: usize,
    done: usize,
}

/// Whether what is poured lies in the contiguous part of main memory first: vitaGL turns there last, so on the
/// Vita's own system it is free while the video memory is full to the last MiB.
static SPARE_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn spare_first(on: bool) {
    SPARE_FIRST.store(on, std::sync::atomic::Ordering::Relaxed);
}

impl Pour {
    /// Room for `len` bytes; None when there is none (or off the Vita).
    #[cfg(target_os = "vita")]
    pub fn begin(len: usize) -> Option<Pour> {
        const PHYCONT: u32 = 2;
        let spare = SPARE_FIRST.load(std::sync::atomic::Ordering::Relaxed);
        // SAFETY: both give a block of the size asked for, mapped for the GPU, or null.
        let at = unsafe {
            let at = if spare { ffi::vgl_memalign(256, len, PHYCONT) } else { core::ptr::null_mut() };
            if at.is_null() { ffi::vglForceAllocAligned(256, len as u32, 1) } else { at }
        }
        .cast::<u8>();
        // Not `then_some(Pour { .. })`: that is made, and dropped (null given back to vitaGL), in either case.
        if at.is_null() {
            return None;
        }
        Some(Pour { at, len, done: 0 })
    }

    #[cfg(not(target_os = "vita"))]
    pub fn begin(_len: usize) -> Option<Pour> {
        None
    }

    /// Copies up to `n` more bytes of `chain`; whether all are there.
    pub fn piece(&mut self, chain: &[u8], n: usize) -> bool {
        let n = n.min(self.len - self.done).min(chain.len().saturating_sub(self.done));
        // SAFETY: `at` holds `len` bytes nobody else has, and `done + n` is in both.
        #[cfg(target_os = "vita")]
        unsafe {
            core::ptr::copy_nonoverlapping(chain.as_ptr().add(self.done), self.at.add(self.done), n);
        }
        self.done += n;
        self.done == self.len || n == 0
    }

    /// Into the texture bound to GL_TEXTURE_2D, as [`install`]; false when it is not whole.
    #[cfg(target_os = "vita")]
    pub fn install(self, format: u32, w: u32, h: u32, levels: u32) -> bool {
        if self.done < self.len {
            return false;
        }
        let at = core::mem::ManuallyDrop::new(self).at;
        // SAFETY: vitaGL has the block from here on.
        unsafe { ffi::vglSetupTexture(GL_TEXTURE_2D, at.cast(), format, GXM_TEXTURE_SWIZZLED, w as i32, h as i32, levels as i32) };
        true
    }

    #[cfg(not(target_os = "vita"))]
    pub fn install(self, _format: u32, _w: u32, _h: u32, _levels: u32) -> bool {
        false
    }
}

#[cfg(target_os = "vita")]
impl Drop for Pour {
    fn drop(&mut self) {
        // SAFETY: from `begin`, never given to vitaGL.
        unsafe { ffi::vglFree(self.at.cast()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(bw: u32, bh: u32) -> Vec<u8> {
        let src: Vec<u8> = (0..(bw * bh) as u8).collect();
        let mut dst = vec![0u8; src.len()];
        swizzle_blocks(&mut dst, &src, bw, bh, 1);
        dst
    }

    #[test]
    fn square_is_morton_with_x_on_odd_bits() {
        // 2x2: (0,0)->0, (0,1)->1, (1,0)->2, (1,1)->3; dst holds the row-major source index.
        assert_eq!(order(2, 2), vec![0, 2, 1, 3]);
        // 4x4: index of (x=3, y=0) is x bits on odd positions: 0b1010 = 10.
        let d = order(4, 4);
        assert_eq!(d[10], 3);
        // index 5 = 0b0101: y bits (even positions) = 0b11, x bits (odd) = 0 -> (x=0, y=3) = 12.
        assert_eq!(d[5], 12);
    }

    #[test]
    fn wide_texture_lays_tiles_side_by_side() {
        // 4x2 blocks: tile 2x2; the second tile (x=2..3) starts at 4.
        let d = order(4, 2);
        assert_eq!(&d[0..4], &[0, 4, 1, 5]);
        assert_eq!(&d[4..8], &[2, 6, 3, 7]);
    }

    #[test]
    fn chain_sizes_follow_block_counts() {
        let l0 = vec![1u8; 8 * 4]; // 8x8 texels = 2x2 blocks of 8 bytes
        let l1 = vec![2u8; 8]; // 4x4
        let l2 = vec![3u8; 8]; // 2x2 still one block
        let c = build_chain(&[(8, 8, &l0), (4, 4, &l1), (2, 2, &l2)], 8).unwrap();
        assert_eq!(c.len(), 32 + 8 + 8);
        assert!(build_chain(&[(12, 4, &l0)], 8).is_none()); // 3 blocks wide: not a power of two
    }
}
