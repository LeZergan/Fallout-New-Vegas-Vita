//! DDS textures on the GPU. DXT1/3/5 stay block-compressed (vitaGL and desktop GL both take
//! S3TC); `skip_mips` drops the largest levels to save VRAM (one level = 1/4 of the size).
//! Uncompressed formats are decoded to RGBA8 (top level only, mipmaps generated).
//!
//! On the Vita (`gxm_direct`) a power-of-two DXT texture gets its whole mip chain through
//! `gxm_tex` (one allocation, no vitaGL realloc); anything else falls back to level 0 only.
//!
//! Slots are stored in a free-list table so texture indices (`usize`) stay stable when
//! textures are freed or evicted. Pinned textures (UI, HUD, sky, water, player rigs) are
//! never evicted by [`TextureCache::prune`]; streamed world and actor textures are
//! reference-counted (`retain`/`release`) and evicted in LRU order once `refs == 0`.

use crate::gxm_tex::{self, Pour};
use crate::sharper::Size;
use nvv_cooked::gputex::{full_chain, GpuTexture};
use glow::HasContext;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const DXT1_RGBA: u32 = 0x83F1;
const DXT3: u32 = 0x83F2;
const DXT5: u32 = 0x83F3;

#[derive(Default, Clone, Copy, Debug)]
pub struct TextureStats {
    /// Textures with a full mip chain built for the GPU directly (Vita).
    pub direct_chains: usize,
    /// Textures uploaded with their top level only.
    pub single_level: usize,
}

struct Slot<T> {
    tex: Option<T>,
    path: Option<String>,
    bytes: usize,
    refs: u32,
    pinned: bool,
    last_used: u64,
    size: Size,
    /// A mod's.
    mods: bool,
}

struct SlotTable<T> {
    slots: Vec<Slot<T>>,
    free_slots: Vec<usize>,
    by_path: HashMap<String, Option<usize>>,
    resident: Arc<Mutex<HashSet<String>>>,
    clock: u64,
    bytes: usize,
}

impl<T: Copy> SlotTable<T> {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_slots: Vec::new(),
            by_path: HashMap::new(),
            resident: Arc::new(Mutex::new(HashSet::new())),
            clock: 0,
            bytes: 0,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn get(&self, i: usize) -> Option<T> {
        self.slots.get(i).and_then(|s| s.tex)
    }

    fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.tex.is_some()).count()
    }

    fn lookup(&self, path: &str) -> Option<Option<usize>> {
        self.by_path.get(path).copied()
    }

    fn mark_missing(&mut self, path: &str) {
        self.by_path.insert(path.to_string(), None);
        self.resident.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_string());
    }

    fn insert(&mut self, path: &str, tex: T, bytes: usize, pinned: bool) -> usize {
        let now = self.tick();
        let slot = Slot {
            tex: Some(tex),
            path: Some(path.to_string()),
            bytes,
            refs: 0,
            pinned,
            last_used: now,
            size: Size::Plain,
            mods: false,
        };
        let id = if let Some(idx) = self.free_slots.pop() {
            self.slots[idx] = slot;
            idx
        } else {
            let idx = self.slots.len();
            self.slots.push(slot);
            idx
        };
        self.bytes += bytes;
        self.by_path.insert(path.to_string(), Some(id));
        self.resident.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_string());
        id
    }

    fn touch_existing(&mut self, path: &str, pin: bool) -> Option<usize> {
        let id = self.by_path.get(path).copied().flatten()?;
        let now = self.tick();
        let s = self.slots.get_mut(id)?;
        if s.tex.is_none() {
            return None;
        }
        if pin {
            s.pinned = true;
        }
        s.last_used = now;
        Some(id)
    }

    fn replace(&mut self, index: usize, new_tex: T, new_bytes: usize) -> Option<T> {
        let now = self.tick();
        let s = self.slots.get_mut(index)?;
        let old_tex = s.tex?;
        let old_bytes = s.bytes;
        s.tex = Some(new_tex);
        s.bytes = new_bytes;
        s.last_used = now;
        self.bytes = self.bytes.saturating_sub(old_bytes) + new_bytes;
        Some(old_tex)
    }

    /// The texture with larger levels that has gone longest without a user or a name in `near`: for the
    /// room it takes. With `near_too`, else the last in `near`.
    fn sharp_far(&self, near: &[usize], near_too: bool) -> Option<usize> {
        let sharp = |i: usize| self.slots.get(i).is_some_and(|s| s.tex.is_some() && matches!(s.size, Size::Sharp(_)));
        let far = (0..self.slots.len()).filter(|&i| sharp(i) && !near.contains(&i)).min_by_key(|&i| self.slots[i].last_used);
        far.or_else(|| near.iter().rev().copied().find(|&i| near_too && sharp(i)))
    }

    /// See [`TextureCache::look_again`].
    fn look_again(&mut self) -> Vec<usize> {
        self.slots.iter_mut().filter(|s| s.size == Size::Only).for_each(|s| s.size = Size::Plain);
        (0..self.slots.len()).filter(|&i| self.slots[i].tex.is_some() && matches!(self.slots[i].size, Size::Sharp(_))).collect()
    }

    fn sharp(&self) -> (usize, usize) {
        self.slots.iter().filter(|s| s.tex.is_some()).fold((0, 0), |(n, b), s| match s.size {
            Size::Sharp(plain) => (n + 1, b + s.bytes.saturating_sub(plain)),
            _ => (n, b),
        })
    }

    fn add_bytes(&mut self, index: usize, extra: usize) {
        if let Some(s) = self.slots.get_mut(index) {
            if s.tex.is_some() {
                s.bytes += extra;
                self.bytes += extra;
            }
        }
    }

    fn retain(&mut self, id: usize) {
        let now = self.tick();
        if let Some(s) = self.slots.get_mut(id) {
            if s.tex.is_some() {
                s.refs = s.refs.saturating_add(1);
                s.last_used = now;
            }
        }
    }

    fn release(&mut self, id: usize) {
        let now = self.tick();
        if let Some(s) = self.slots.get_mut(id) {
            if s.tex.is_some() {
                s.refs = s.refs.saturating_sub(1);
                s.last_used = now;
            }
        }
    }

    fn take(&mut self, id: usize) -> Option<T> {
        let s = self.slots.get_mut(id)?;
        let tex = s.tex.take()?;
        self.bytes = self.bytes.saturating_sub(s.bytes);
        if let Some(path) = s.path.take() {
            if self.by_path.get(&path).copied().flatten() == Some(id) {
                self.by_path.remove(&path);
            }
            self.resident.lock().unwrap_or_else(|e| e.into_inner()).remove(&path);
        }
        s.bytes = 0;
        s.refs = 0;
        s.pinned = false;
        self.free_slots.push(id);
        Some(tex)
    }

    fn evict_lru(&mut self, max_bytes: usize) -> Vec<T> {
        if self.bytes <= max_bytes {
            return Vec::new();
        }
        let mut candidates: Vec<(u64, usize)> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.tex.is_some() && !s.pinned && s.refs == 0)
            .map(|(i, s)| (s.last_used, i))
            .collect();
        candidates.sort_unstable_by_key(|&(used, _)| used);
        let mut evicted = Vec::new();
        for (_, id) in candidates {
            if self.bytes <= max_bytes {
                break;
            }
            if let Some(tex) = self.take(id) {
                evicted.push(tex);
            }
        }
        evicted
    }
}

pub struct TextureCache {
    table: SlotTable<glow::Texture>,
    white: glow::Texture,
    /// Bytes uploaded (compressed sizes for DXT). Kept in sync with `table.bytes`.
    pub bytes: usize,
    /// Soft cap for streamed textures before [`Self::prune`] evicts unused (`refs == 0`) slots.
    /// `usize::MAX` on desktop; set to `38 MiB` on the Vita.
    pub budget_bytes: usize,
    /// What of the budget is kept for the textures mods bring, and which those are by their names.
    pub mods_share: usize,
    /// What larger levels may take whatever the plain ones do, over the budget.
    pub sharp_share: usize,
    pub of_mods: Option<Box<dyn Fn(&str) -> bool>>,
    /// Most mip levels uploaded per texture through glCompressedTexImage2D. 1 on the Vita:
    /// vitaGL grows a compressed texture's storage with sceClibMspaceRealloc for each level
    /// above 0, and that copy ran past the end of the VRAM pool (two core dumps on the user's Vita).
    pub max_levels: u32,
    /// Vita: build DXT mip chains in GPU order and install them with vglSetupTexture.
    pub gxm_direct: bool,
    /// The GPU had no room for something since this was last taken back to false: whoever
    /// holds what can be done without gives it back.
    pub no_room: bool,
    /// The upload that just failed did so for want of room.
    refused: bool,
    pub stats: TextureStats,
}

impl TextureCache {
    pub fn new(gl: &glow::Context) -> TextureCache {
        let white = unsafe {
            let t = gl.create_texture().expect("texture");
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                1,
                1,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&[255, 255, 255, 255])),
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            t
        };
        TextureCache {
            table: SlotTable::new(),
            white,
            bytes: 0,
            budget_bytes: usize::MAX,
            mods_share: 0,
            sharp_share: 0,
            of_mods: None,
            max_levels: u32::MAX,
            gxm_direct: false,
            no_room: false,
            refused: false,
            stats: TextureStats::default(),
        }
    }

    pub fn white(&self) -> glow::Texture {
        self.white
    }

    pub fn get(&self, i: usize) -> glow::Texture {
        self.table.get(i).unwrap_or(self.white)
    }

    pub fn len(&self) -> usize {
        self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.len() == 0
    }

    /// Shared set of texture names currently resident (or known-missing) in this cache,
    /// used by background streaming workers to skip redundant disk reads.
    pub fn resident_set(&self) -> Arc<Mutex<HashSet<String>>> {
        self.table.resident.clone()
    }

    /// Index of an already loaded (or known-missing) texture, for a user that keeps it and
    /// never releases it: the slot is pinned. A streamed slot found here and kept without
    /// a pin was evicted under its user, its index then given to another texture (whole
    /// rooms in a riot of wrong colours in Vikki and Vance, 2026-12-01).
    pub fn lookup(&mut self, path: &str) -> Option<Option<usize>> {
        let found = self.table.lookup(path)?;
        if found.is_some() {
            self.table.touch_existing(path, true);
        }
        Some(found)
    }

    /// [`Self::lookup`] for a streamed user, which `retain`s what it keeps (no pin).
    pub fn lookup_shared(&self, path: &str) -> Option<Option<usize>> {
        self.table.lookup(path)
    }

    pub fn mark_missing(&mut self, path: &str) {
        self.table.mark_missing(path);
    }

    /// Increments the reference count of a streamed texture slot so [`Self::prune`] keeps it.
    pub fn retain(&mut self, id: usize) {
        self.table.retain(id);
    }

    /// Decrements the reference count of a streamed texture slot.
    pub fn release(&mut self, id: usize) {
        self.table.release(id);
    }

    /// Frees a texture slot immediately and reclaims its GPU memory.
    pub fn free(&mut self, gl: &glow::Context, id: usize) {
        if let Some(tex) = self.table.take(id) {
            unsafe { gl.delete_texture(tex) };
            self.bytes = self.table.bytes;
        }
    }

    /// Evicts unpinned textures with `refs == 0` in LRU order until `self.bytes <= max_bytes`.
    pub fn prune(&mut self, gl: &glow::Context, max_bytes: usize) -> usize {
        let evicted = self.table.evict_lru(max_bytes);
        let n = evicted.len();
        for tex in evicted {
            unsafe { gl.delete_texture(tex) };
        }
        self.bytes = self.table.bytes;
        n
    }

    /// Evicts all unpinned textures with `refs == 0` (used on interior/worldspace transitions).
    pub fn prune_all_unused(&mut self, gl: &glow::Context) -> usize {
        self.prune(gl, 0)
    }

    /// Evicts all unpinned textures with `refs == 0` regardless of `budget_bytes`.
    pub fn prune_unused(&mut self, gl: &glow::Context) -> usize {
        self.prune_all_unused(gl)
    }

    /// Uploads a raw RGBA picture (interface fonts, intro frame), pinned, clamped at edges.
    /// If `path` is already present, replaces its texture in place instead of leaking it.
    pub fn load_rgba(&mut self, gl: &glow::Context, path: &str, width: u32, height: u32, rgba: &[u8]) -> Option<usize> {
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if rgba.len() < expected {
            return None;
        }
        let t = unsafe {
            let t = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba)),
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            t
        };
        let id = if let Some(existing) = self.table.touch_existing(path, true) {
            if let Some(old) = self.table.replace(existing, t, rgba.len()) {
                unsafe { gl.delete_texture(old) };
            }
            existing
        } else {
            self.table.insert(path, t, rgba.len(), true)
        };
        self.bytes = self.table.bytes;
        Some(id)
    }

    /// Uploads an alpha mask (`width` x `height` bytes: the cooked Chinese characters) as a
    /// white picture with that alpha (luminance-alpha, two bytes a texel), pinned.
    pub fn load_mask(&mut self, gl: &glow::Context, path: &str, width: u32, height: u32, alpha: &[u8]) -> Option<usize> {
        let n = (width as usize).checked_mul(height as usize)?;
        if alpha.len() < n {
            return None;
        }
        let la: Vec<u8> = alpha[..n].iter().flat_map(|&a| [255, a]).collect();
        self.load_plain(gl, path, (width, height), glow::LUMINANCE_ALPHA, &la)
    }

    /// Uploads `width` x `height` single bytes (the depths under the water), pinned.
    pub fn load_grey(&mut self, gl: &glow::Context, path: &str, width: u32, height: u32, grey: &[u8]) -> Option<usize> {
        if grey.len() < (width as usize).checked_mul(height as usize)? {
            return None;
        }
        self.load_plain(gl, path, (width, height), glow::LUMINANCE, grey)
    }

    /// Uploads bytes of `format` with no levels of detail, pinned; the size already checked.
    fn load_plain(&mut self, gl: &glow::Context, path: &str, (width, height): (u32, u32), format: u32, la: &[u8]) -> Option<usize> {
        let t = unsafe {
            let t = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                format as i32,
                width as i32,
                height as i32,
                0,
                format,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(la)),
            );
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            t
        };
        let id = self.table.insert(path, t, la.len(), true);
        self.bytes = self.table.bytes;
        Some(id)
    }

    /// A DDS decoded to RGBA and uploaded with a mip chain made from it: a small picture
    /// drawn much smaller than it is (the loading roulette: 256 texels drawn about 50
    /// pixels wide), smooth where its compressed single level shimmered and broke up.
    pub fn load_dds_smooth(&mut self, gl: &glow::Context, path: &str, bytes: &[u8]) -> Option<usize> {
        if let Some(existing) = self.table.touch_existing(path, true) {
            return Some(existing);
        }
        let h = fnv_dds::DdsHeader::parse(bytes).ok()?;
        let format = h.format().ok()?;
        let (w, hh) = h.level_dims(0);
        let src = bytes.get(h.data_offset()..h.data_offset() + format.level_size(w, hh))?;
        let rgba = match format.block_bytes() {
            Some(_) => fnv_dds::decode_blocks(format, w, hh, src)?,
            None => fnv_dds::to_rgba8(format, src)?,
        };
        let id = self.load_rgba(gl, path, w, hh, &rgba)?;
        if w.is_power_of_two() && hh.is_power_of_two() {
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(self.get(id)));
                gl.generate_mipmap(glow::TEXTURE_2D);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
            }
            self.table.add_bytes(id, rgba.len() / 3);
            self.bytes = self.table.bytes;
        }
        Some(id)
    }

    /// Uploads a pinned DDS file; None when it cannot be read. Reuses an existing slot if
    /// `path` is already loaded.
    pub fn load_dds(&mut self, gl: &glow::Context, path: &str, bytes: &[u8], skip_mips: u32) -> Option<usize> {
        if let Some(existing) = self.table.touch_existing(path, true) {
            return Some(existing);
        }
        let Some((tex, uploaded_bytes)) = self.upload_raw(gl, bytes, skip_mips) else {
            // No room on the GPU now is not a missing file: the next to want it asks again.
            if !std::mem::take(&mut self.refused) {
                self.table.mark_missing(path);
            }
            return None;
        };
        let id = self.table.insert(path, tex, uploaded_bytes, true);
        self.mark_mods(id);
        self.bytes = self.table.bytes;
        Some(id)
    }

    /// Uploads a streamed (unpinned, ref-counted) DDS file; None when it cannot be read.
    /// Callers should [`Self::retain`] / [`Self::release`] the returned slot.
    pub fn load_dds_streamed(&mut self, gl: &glow::Context, path: &str, bytes: &[u8], skip_mips: u32) -> Option<usize> {
        if let Some(existing) = self.table.touch_existing(path, false) {
            return Some(existing);
        }
        if matches!(self.table.lookup(path), Some(None)) {
            return None;
        }
        let Some((tex, uploaded_bytes)) = self.upload_raw(gl, bytes, skip_mips) else {
            // No room on the GPU now is not a missing file: the next to want it asks again.
            if !std::mem::take(&mut self.refused) {
                self.table.mark_missing(path);
            }
            return None;
        };
        let id = self.table.insert(path, tex, uploaded_bytes, false);
        self.mark_mods(id);
        self.bytes = self.table.bytes;
        Some(id)
    }

    /// Uploads a DDS file into texture `index` in place of what it held (the old picture's
    /// memory given back): one slot reused for pictures shown one at a time (the main
    /// menu's slideshow, loading screens). False, and the slot unchanged, when the file cannot be read.
    pub fn replace_dds(&mut self, gl: &glow::Context, index: usize, bytes: &[u8], skip_mips: u32) -> bool {
        if self.table.get(index).is_none() {
            return false;
        }
        let Some((new_tex, new_bytes)) = self.upload_raw(gl, bytes, skip_mips) else {
            return false;
        };
        if let Some(old_tex) = self.table.replace(index, new_tex, new_bytes) {
            unsafe { gl.delete_texture(old_tex) };
            self.bytes = self.table.bytes;
            true
        } else {
            unsafe { gl.delete_texture(new_tex) };
            false
        }
    }

    fn mark_mods(&mut self, id: usize) {
        let Some(slot) = self.table.slots.get_mut(id) else { return };
        slot.mods = self.of_mods.as_ref().zip(slot.path.as_deref()).is_some_and(|(of, path)| of(path));
    }

    /// How many textures of mods are on the GPU, and their bytes without larger levels.
    pub fn mods(&self) -> (usize, usize) {
        let own = self.table.slots.iter().filter(|s| s.tex.is_some() && s.mods);
        own.fold((0, 0), |(n, b), s| (n + 1, b + if let Size::Sharp(plain) = s.size { plain } else { s.bytes }))
    }

    /// The cooked name of streamed or kept texture `id`.
    pub fn name(&self, id: usize) -> Option<&str> {
        self.table.slots.get(id).filter(|s| s.tex.is_some())?.path.as_deref()
    }

    /// The name of texture `id` when nobody has looked yet whether there is a larger one of it.
    pub fn plain_name(&self, id: usize) -> Option<&str> {
        self.table.slots.get(id).filter(|s| s.tex.is_some() && s.size == Size::Plain)?.path.as_deref()
    }

    pub fn set_size(&mut self, id: usize, size: Size) {
        if let Some(s) = self.table.slots.get_mut(id) {
            s.size = size;
        }
    }

    pub fn bytes_of(&self, id: usize) -> usize {
        self.table.slots.get(id).map_or(0, |s| s.bytes)
    }

    /// The bytes of texture `id` without its larger levels.
    pub fn plain_bytes(&self, id: usize) -> usize {
        self.table.slots.get(id).map_or(0, |s| if let Size::Sharp(plain) = s.size { plain } else { s.bytes })
    }

    /// Whether texture `id` has larger levels now.
    pub fn is_sharp(&self, id: usize) -> bool {
        self.table.slots.get(id).is_some_and(|s| s.tex.is_some() && matches!(s.size, Size::Sharp(_)))
    }

    /// Other levels are wanted than before: those without larger ones are asked about again. The rest.
    pub fn look_again(&mut self) -> Vec<usize> {
        self.table.look_again()
    }

    /// How many textures have larger levels now, and the bytes those take over the plain ones.
    pub fn sharp(&self) -> (usize, usize) {
        self.table.sharp()
    }

    /// Whether the plain textures have come into the last sixteenth of the budget while others have
    /// larger levels.
    pub fn over_share(&self) -> bool {
        self.bytes > self.budget_bytes - self.budget_bytes / 16 && (self.sharp_share == 0 || self.sharp().1 > self.sharp_share)
    }

    /// See [`SlotTable::sharp_far`].
    pub fn sharp_far(&self, near: &[usize], near_too: bool) -> Option<usize> {
        self.table.sharp_far(near, near_too)
    }

    /// Texture `id` made of `bytes`, the same picture at another size (`poured`: its chain, on the GPU
    /// already), under the same number. False, and it stays as it was, without the room.
    pub fn resize(&mut self, gl: &glow::Context, id: usize, bytes: &[u8], poured: Option<Pour>, plain: bool) -> bool {
        let (Some(t), had) = (GpuTexture::parse(bytes), self.bytes_of(id)) else { return false };
        let before = match self.table.slots.get(id).map(|s| s.size) {
            Some(Size::Sharp(plain)) => plain,
            Some(_) => had,
            None => return false,
        };
        if self.no_room {
            return false;
        }
        let new = match poured {
            Some(p) => unsafe {
                let Ok(tex) = gl.create_texture() else { return false };
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                Self::set_sampling(gl, true);
                if !p.install(Self::formats(t.dxt).1, t.width, t.height, t.levels) {
                    gl.delete_texture(tex);
                    return false;
                }
                Self::set_sampling(gl, true);
                Some((tex, t.chain.len()))
            },
            // On the Vita it did not get its room.
            None if cfg!(target_os = "vita") => None,
            None => self.upload_stored(gl, &t),
        };
        let Some((tex, len)) = new else { return false };
        if let Some(old) = self.table.replace(id, tex, len) {
            unsafe { gl.delete_texture(old) };
        }
        self.bytes = self.table.bytes;
        self.set_size(id, if plain { Size::Plain } else { Size::Sharp(before) });
        true
    }

    /// The block format as GL and as the GPU name it.
    fn formats(dxt: u8) -> (u32, u32) {
        match dxt {
            1 => (DXT1_RGBA, gxm_tex::GXM_UBC1_ABGR),
            3 => (DXT3, gxm_tex::GXM_UBC2_ABGR),
            _ => (DXT5, gxm_tex::GXM_UBC3_ABGR),
        }
    }

    unsafe fn set_sampling(gl: &glow::Context, mipmapped: bool) {
        let min = if mipmapped { glow::LINEAR_MIPMAP_LINEAR } else { glow::LINEAR };
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, min as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
    }

    /// No room for `tex`'s picture: vitaGL has waited seconds for some already, and its way
    /// with single levels would wait as long and then write to address 0.
    fn refuse(&mut self, gl: &glow::Context, tex: glow::Texture) -> Option<(glow::Texture, usize)> {
        unsafe { gl.delete_texture(tex) };
        (self.no_room, self.refused) = (true, true);
        None
    }

    /// The bytes the larger levels (`nvv_cooked::fine`) may still take: the last eighth of the
    /// budget is the plain levels', and what is left of the mods' share theirs.
    pub fn room(&self) -> usize {
        let theirs = if self.mods_share == 0 { 0 } else { self.mods_share.saturating_sub(self.mods().1) };
        let left = (self.budget_bytes - self.budget_bytes / 8).saturating_sub(self.bytes + theirs);
        if self.sharp_share == 0 { left } else { left.max(self.sharp_share.saturating_sub(self.sharp().1)) }
    }

    /// The budget with what the larger levels have of their own share: their bytes do not push plain ones out.
    pub fn budget_now(&self) -> usize {
        self.budget_bytes.saturating_add(if self.sharp_share == 0 { 0 } else { self.sharp().1.min(self.sharp_share) })
    }

    /// A texture stored for the GPU (`nvv_cooked::gputex`): on the Vita one copy.
    fn upload_stored(&mut self, gl: &glow::Context, t: &GpuTexture) -> Option<(glow::Texture, usize)> {
        let (glf, gxmf) = Self::formats(t.dxt);
        unsafe {
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            if self.gxm_direct && t.levels > 1 {
                Self::set_sampling(gl, true); // before install: vitaGL keeps the mip count only then
                if gxm_tex::install(t.chain, gxmf, t.width, t.height, t.levels) {
                    Self::set_sampling(gl, true);
                    self.stats.direct_chains += 1;
                    return Some((tex, t.chain.len()));
                }
                if cfg!(target_os = "vita") {
                    return self.refuse(gl, tex);
                }
            }
            let mut uploaded = 0;
            let levels = t.rows();
            for (l, (w, h, data)) in levels.iter().take(self.max_levels as usize).enumerate() {
                if !gxm_tex::fits(data.len()) {
                    return self.refuse(gl, tex);
                }
                gl.compressed_tex_image_2d(glow::TEXTURE_2D, l as i32, glf as i32, *w as i32, *h as i32, 0, data.len() as i32, data);
                uploaded += data.len();
            }
            let whole = levels.len() <= self.max_levels as usize;
            if !whole {
                self.stats.single_level += 1;
            }
            Self::set_sampling(gl, whole);
            Some((tex, uploaded))
        }
    }

    fn upload_raw(&mut self, gl: &glow::Context, bytes: &[u8], skip_mips: u32) -> Option<(glow::Texture, usize)> {
        self.refused = self.no_room;
        if self.no_room {
            return None; // told so already and nothing given back since
        }
        if let Some(t) = GpuTexture::parse(bytes) {
            return self.upload_stored(gl, &t);
        }
        let h = fnv_dds::DdsHeader::parse(bytes).ok()?;
        if h.is_cubemap() {
            return None;
        }
        let format = h.format().ok()?;
        let levels = h.levels();
        unsafe {
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            let formats = match format {
                fnv_dds::Format::Dxt1 => Some((DXT1_RGBA, gxm_tex::GXM_UBC1_ABGR)),
                fnv_dds::Format::Dxt3 => Some((DXT3, gxm_tex::GXM_UBC2_ABGR)),
                fnv_dds::Format::Dxt5 => Some((DXT5, gxm_tex::GXM_UBC3_ABGR)),
                _ => None,
            };
            let mut mipmapped = false;
            let mut uploaded_bytes = 0usize;
            if let Some((glf, gxmf)) = formats {
                // The levels kept, as (width, height, stored bytes).
                let skip = skip_mips.min(levels.saturating_sub(1));
                let mut offset = h.data_offset();
                let mut kept: Vec<(u32, u32, &[u8])> = Vec::new();
                for l in 0..levels {
                    let (w, hh) = h.level_dims(l);
                    let size = format.level_size(w, hh);
                    let Some(data) = bytes.get(offset..offset + size) else { break };
                    offset += size;
                    if l >= skip {
                        kept.push((w, hh, data));
                    }
                }
                if kept.is_empty() {
                    gl.delete_texture(tex);
                    return None;
                }
                let (top_w, top_h) = (kept[0].0, kept[0].1);
                let complete = kept.len() as u32 == full_chain(top_w, top_h);

                // Vita: the whole chain in one go.
                if self.gxm_direct && complete && kept.len() > 1 {
                    let block = format.block_bytes().unwrap_or(16);
                    if let Some(chain) = gxm_tex::build_chain(&kept, block) {
                        Self::set_sampling(gl, true); // before install: vitaGL keeps the mip count only then
                        if gxm_tex::install(&chain, gxmf, top_w, top_h, kept.len() as u32) {
                            Self::set_sampling(gl, true);
                            self.stats.direct_chains += 1;
                            return Some((tex, chain.len()));
                        }
                        if cfg!(target_os = "vita") {
                            return self.refuse(gl, tex);
                        }
                    }
                }

                let mut uploaded = 0u32;
                for &(w, hh, data) in &kept {
                    if uploaded >= self.max_levels {
                        break;
                    }
                    if !gxm_tex::fits(data.len()) {
                        return self.refuse(gl, tex);
                    }
                    gl.compressed_tex_image_2d(glow::TEXTURE_2D, uploaded as i32, glf as i32, w as i32, hh as i32, 0, data.len() as i32, data);
                    uploaded_bytes += data.len();
                    uploaded += 1;
                }
                // ES 2 samples an incomplete mip chain as black: mipmap only complete chains.
                mipmapped = uploaded == full_chain(top_w, top_h);
                if uploaded == 1 {
                    self.stats.single_level += 1;
                }
            } else {
                let (w, hh) = h.level_dims(0);
                let size = format.level_size(w, hh);
                let Some(src) = bytes.get(h.data_offset()..h.data_offset() + size) else {
                    gl.delete_texture(tex);
                    return None;
                };
                let Some(rgba) = fnv_dds::to_rgba8(format, src) else {
                    gl.delete_texture(tex);
                    return None;
                };
                if !gxm_tex::fits(rgba.len()) {
                    return self.refuse(gl, tex);
                }
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA as i32,
                    w as i32,
                    hh as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&rgba)),
                );
                uploaded_bytes += rgba.len();
                if w.is_power_of_two() && hh.is_power_of_two() {
                    gl.generate_mipmap(glow::TEXTURE_2D);
                    uploaded_bytes += rgba.len() / 3;
                    mipmapped = true;
                }
            }
            Self::set_sampling(gl, mipmapped);
            Some((tex, uploaded_bytes))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_levels_go_back_the_farthest_first() {
        let mut t: SlotTable<u32> = SlotTable::new();
        let ids: Vec<usize> = (0..4).map(|k| t.insert(&format!("{k}.dds"), k, 100, false)).collect();
        assert_eq!(t.sharp_far(&ids, true), None);
        for &i in &ids[..3] {
            t.slots[i].size = Size::Sharp(100);
            t.replace(i, 9, 400);
        }
        assert_eq!((t.sharp(), t.bytes), ((3, 900), 1300));
        // Those near the eye keep theirs, unless the plain ones need the room.
        assert_eq!(t.sharp_far(&[ids[0], ids[3]], false), Some(ids[1]));
        assert_eq!(t.sharp_far(&ids, false), None);
        assert_eq!(t.sharp_far(&ids, true), Some(ids[2]));
        // Another quality: those without larger levels are asked about again, the others named.
        t.slots[ids[3]].size = Size::Only;
        assert_eq!((t.look_again(), t.slots[ids[3]].size), (ids[..3].to_vec(), Size::Plain));
        // One that comes in anew under the number is a plain one.
        t.take(ids[1]);
        let again = t.insert("5.dds", 5, 100, false);
        assert_eq!((again, t.slots[again].size, t.sharp()), (ids[1], Size::Plain, (2, 600)));
    }

    #[test]
    fn slot_table_evicts_lru_unpinned_and_reuses_slots() {
        let mut t: SlotTable<u32> = SlotTable::new();
        let a = t.insert("a.dds", 10, 1000, false);
        let b = t.insert("b.dds", 20, 2000, false);
        let c = t.insert("c.dds", 30, 3000, true); // pinned
        assert_eq!(t.bytes, 6000);
        assert_eq!(t.len(), 3);
        assert!(t.resident.lock().unwrap().contains("a.dds"));

        // Retain `a` so only `b` can be evicted.
        t.retain(a);
        let evicted = t.evict_lru(4000);
        assert_eq!(evicted, vec![20]);
        assert_eq!(t.bytes, 4000);
        assert_eq!(t.len(), 2);
        assert_eq!(t.get(b), None);
        assert_eq!(t.lookup("b.dds"), None);
        assert!(!t.resident.lock().unwrap().contains("b.dds"));

        // Release `a` and evict to 0: `a` goes, pinned `c` stays.
        t.release(a);
        let evicted = t.evict_lru(0);
        assert_eq!(evicted, vec![10]);
        assert_eq!(t.bytes, 3000);
        assert_eq!(t.get(c), Some(30));

        // Slot reuse + replace + take accounting.
        let d = t.insert("d.dds", 40, 500, false);
        assert!(d == a || d == b);
        assert_eq!(t.bytes, 3500);
        assert_eq!(t.replace(d, 41, 1500), Some(40));
        assert_eq!(t.bytes, 4500);
        assert_eq!(t.get(d), Some(41));
        assert_eq!(t.take(d), Some(41));
        assert_eq!(t.bytes, 3000);
        assert_eq!(t.lookup("d.dds"), None);
        assert!(!t.resident.lock().unwrap().contains("d.dds"));
        let e = t.insert("e.dds", 42, 250, false);
        assert_eq!(e, d);
    }
}

/// A DDS's top level decoded to RGBA (width, height, texels, top row first); None when it
/// cannot be read.
pub fn decode_dds_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let h = fnv_dds::DdsHeader::parse(bytes).ok()?;
    let format = h.format().ok()?;
    let (w, hh) = h.level_dims(0);
    let src = bytes.get(h.data_offset()..h.data_offset() + format.level_size(w, hh))?;
    let rgba = match format.block_bytes() {
        Some(_) => fnv_dds::decode_blocks(format, w, hh, src)?,
        None => fnv_dds::to_rgba8(format, src)?,
    };
    Some((w, hh, rgba))
}
