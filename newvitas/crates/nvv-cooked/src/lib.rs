//! Cooked cells: everything static in one exterior cell or interior, baked on the PC into what
//! the Vita's GPU takes as it is, so the Vita parses no NIF and draws a cell in few calls.
//! Derived from the user's own game files; never distributed.
//!
//! The geometry lies in pages: one vertex and one index buffer that many batches share, so
//! that going from one batch to the next binds nothing (vitaGL keeps the vertex layout it
//! built as long as the buffer stays the same). A batch is one look (texture, alpha mode,
//! tier, sides) in one 1024-unit chunk: a range of its page's indices, and up to three more
//! ranges that draw it with fewer triangles from farther away.
//!
//! Layout (little endian), packed as `codec` says:
//! ```text
//! "NVC2" | u32 world | i32 x | i32 y | f32 origin[3]
//! u32 n_textures, then per texture: u16 len + UTF-8 file name (in the cooked tex/ folder)
//! u8 has_heights, then 33*33 f32 heights (world units) when set
//! u32 n_pages, then per page: u32 n_vertices | u32 n_indices
//! u32 n_batches, then per batch:
//!   u16 texture (0xFFFF = none) | u8 alpha kind (0 opaque, 1 test, 2 blend, 3 add) | u8 alpha ref
//!   u8 tier | u8 cell | u8 flags (1 = two-sided) | u8 uv exponent | u16 page | u16 0
//!   f32 center[3] (cell-local) | f32 radius | 4 x (u32 first index | u32 index count)
//! every page's vertices (16 B each), then every page's u16 indices
//! ```
//! Vertex (16 B): i16 position[3] in half units around the origin (so +-16384 units), i8
//! normal[2] (octahedral), i16 uv[2] in steps of 2^exponent / 2048, u8 colour[4].

use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 4] = b"NVC2";
pub const VERTEX_BYTES: usize = 16;
/// Where a vertex holds its normal, texture coordinates and colour.
pub const NORMAL_AT: usize = 6;
pub const UV_AT: usize = 8;
pub const COLOR_AT: usize = 12;
/// Texture repeats per stored step, at exponent 0.
pub const UV_STEP: f32 = 1.0 / 2048.0;
/// A batch's index ranges: as baked, then at most this far from it in world units.
pub const LOD_ERRORS: [f32; 4] = [0.0, 2.0, 4.0, 8.0];
/// The same for the distant squares, which are never seen from nearer than a loaded cell (4,096
/// units): their objects already are this far from the game's own at the first level. The
/// ground keeps its first two whole: near the loaded cells the drawing sinks it under them,
/// vertex by vertex.
pub const DISTANT_LOD_ERRORS: [f32; 4] = [8.0, 20.0, 50.0, 110.0];
/// The horizon: a worldspace's whole land and its tall landmarks in blocks of this many cells a
/// side, always loaded and drawn where no distant square is. Their files lie with the squares'
/// under the worldspace's ID with [`HORIZON`] in it; a batch's `cell` is the square it stands
/// for, (dx << 2) | dy in squares, or [`NO_CELL`] for the land of the whole block in one; its units are [`HORIZON_SCALE`] long.
pub const HORIZON_CELLS: i32 = 16;
pub const HORIZON: u32 = 0x8000_0000;
pub const HORIZON_SCALE: f32 = 4.0;
/// Its levels, in world units: it is never nearer than two squares.
pub const HORIZON_LOD_ERRORS: [f32; 4] = [500.0, 1000.0, 2000.0, 2000.0];
/// `alpha_ref` of an opaque batch that is the solid part of alpha-tested shapes: drawn without
/// the test, after the opaque world like the rest of them.
pub const SOLID_CUTOUT: u8 = 1;
/// The most vertices of a page (its indices are u16).
pub const PAGE_VERTICES: usize = 65_535;
/// World units per stored position step.
pub const POS_SCALE: f32 = 0.5;
pub const NO_TEXTURE: u16 = 0xFFFF;
/// `Batch::cell` for a batch that belongs to no single cell.
pub const NO_CELL: u8 = 0xFF;
pub const LAND_VERTS: usize = 33 * 33;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Tier {
    TerrainBase = 0,
    TerrainLayer = 1,
    /// Objects drawn to the fog distance.
    Large = 2,
    /// Small objects (clutter, plants), drawn only near the camera.
    Small = 3,
    /// Medium objects (bushes, groups of plants, carts), drawn to a middle distance.
    Medium = 4,
}

impl Tier {
    pub fn from_u8(v: u8) -> Tier {
        match v {
            0 => Tier::TerrainBase,
            1 => Tier::TerrainLayer,
            3 => Tier::Small,
            4 => Tier::Medium,
            _ => Tier::Large,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlphaKind {
    Opaque = 0,
    Test = 1,
    Blend = 2,
    /// Additive (NiAlphaProperty's destination factor ONE).
    Add = 3,
    /// The picture times its colour (soft shadows round furniture and lamps).
    Multiply = 4,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub texture: u16,
    pub alpha: AlphaKind,
    /// Alpha-tested: the threshold; blended: its view-angle falloff ([`falloff::of`]).
    pub alpha_ref: u8,
    pub tier: Tier,
    /// The batch's cell inside its square: for cooked cells the 1024-unit chunk (0..15); for
    /// LOD squares the cell an object block segment belongs to, as (dx << 2) | dy (x-major,
    /// world.md §7), or NO_CELL for the terrain.
    pub cell: u8,
    /// Seen from both sides (NiStencilProperty DRAW_BOTH); else only from its front.
    pub two_sided: bool,
    /// Its texture shows as it is, with no light on it.
    pub unlit: bool,
    /// What an unlit batch takes its colour from (`emittance`), 0: nothing, as it is.
    pub emit: u16,
    /// How many steps it is lifted off what it lies on ([`lying::mark`]); not in the file.
    pub lies: u8,
    /// The stored texture coordinates count steps of `UV_STEP * 2^uv_exp`.
    pub uv_exp: u8,
    pub center: [f32; 3],
    pub radius: f32,
    pub page: u16,
    /// What to draw, by level ([`LOD_ERRORS`]); a level that saves little repeats the one before.
    pub lods: [Span; 4],
}

/// A range of a page's indices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub first: u32,
    pub count: u32,
}

/// One vertex and one index buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub vertices: Vec<u8>,
    pub indices: Vec<u16>,
}

impl Page {
    pub fn vertex_count(&self) -> usize {
        self.vertices.len() / VERTEX_BYTES
    }
}

impl Batch {
    /// Texture repeats per stored step.
    pub fn uv_scale(&self) -> f32 {
        UV_STEP * (1u32 << self.uv_exp.min(15)) as f32
    }

    pub fn triangles(&self) -> usize {
        self.lods[0].count as usize / 3
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CookedCell {
    pub world: u32,
    pub grid: (i32, i32),
    pub origin: [f32; 3],
    pub textures: Vec<String>,
    pub heights: Option<Vec<f32>>,
    pub pages: Vec<Page>,
    pub batches: Vec<Batch>,
}

/// A unit vector as two bytes: its place on an octahedron unfolded onto a square (the
/// vertex shader folds it back).
pub fn octahedral(n: [f32; 3]) -> [i8; 2] {
    let l = n[0].abs() + n[1].abs() + n[2].abs();
    if l < 1e-6 {
        return [0, 0];
    }
    let (x, y) = (n[0] / l, n[1] / l);
    let side = |v: f32| if v >= 0.0 { 1.0 } else { -1.0 };
    let (x, y) = if n[2] < 0.0 { ((1.0 - y.abs()) * side(x), (1.0 - x.abs()) * side(y)) } else { (x, y) };
    [(x * 127.0).round() as i8, (y * 127.0).round() as i8]
}

/// Appends one vertex. `pos` is cell-local (world minus origin), `uv` in texture repeats.
pub fn pack_vertex(out: &mut Vec<u8>, pos: [f32; 3], normal: [f32; 3], uv: [f32; 2], uv_exp: u8, color: [u8; 4]) {
    let short = |v: f32| (v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16).to_le_bytes();
    for p in pos {
        out.extend_from_slice(&short(p / POS_SCALE));
    }
    out.extend(octahedral(normal).map(|v| v as u8));
    for t in uv {
        out.extend_from_slice(&short(t / (UV_STEP * (1u32 << uv_exp) as f32)));
    }
    out.extend_from_slice(&color);
}

/// The smallest exponent that holds texture coordinates up to `reach` repeats from 0.
pub fn uv_exp_for(reach: f32) -> u8 {
    (0..12).find(|e| reach <= 32_000.0 * UV_STEP * (1u32 << e) as f32).unwrap_or(12)
}

/// Cell-local positions this format can hold.
pub fn fits(pos: [f32; 3]) -> bool {
    let limit = i16::MAX as f32 * POS_SCALE;
    pos.iter().all(|p| p.abs() <= limit)
}

pub fn file_name(world: u32, grid: (i32, i32)) -> String {
    format!("{world:08X}_{}_{}.nvc", grid.0, grid.1)
}

/// Folders of the cooked exterior cells and of the distant LOD squares.
pub const EXTERIOR_DIR: &str = "exterior";
pub const DISTANT_DIR: &str = "distant";

/// Cells per side of the folders a worldspace's cooked files are spread over.
pub const SHARD_CELLS: i32 = 8;

/// A cooked exterior cell's or LOD square's file: `<sub>/<x div 8>_<y div 8>/<file name>`, so
/// no folder holds more than 64 files (opening files in big folders is slow on the Vita's card).
pub fn cell_path(dir: &std::path::Path, sub: &str, world: u32, grid: (i32, i32)) -> std::path::PathBuf {
    let shard = format!("{}_{}", grid.0.div_euclid(SHARD_CELLS), grid.1.div_euclid(SHARD_CELLS));
    dir.join(sub).join(shard).join(file_name(world, grid))
}

/// Magic of a file packed by an earlier cook (zlib): `NVZ1`, the unpacked length (u32), then
/// the zlib stream. Still read; new files are `NVZ2` ([`codec`]).
const PACK_MAGIC: &[u8; 4] = b"NVZ1";

/// Packs a cooked file's bytes.
pub fn pack(bytes: &[u8]) -> Vec<u8> {
    codec::pack(bytes)
}

/// Packs a small file as tightly as zlib can (`NVZ1`): the lip movements are 52,000 files of
/// a few hundred bytes, read one at a time.
pub fn pack_small(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(PACK_MAGIC.to_vec(), flate2::Compression::best());
    e.get_mut().extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    e.write_all(bytes).and_then(|()| e.finish()).expect("zlib into memory")
}

/// The bytes of a cooked file, unpacked when it is packed.
pub fn unpack(bytes: &[u8]) -> io::Result<std::borrow::Cow<'_, [u8]>> {
    match codec::open(bytes)? {
        None => {}
        Some((filter, len, payload)) => return codec::unfilter(filter, len, payload).map(std::borrow::Cow::Owned),
    }
    if bytes.len() < 8 || &bytes[..4] != PACK_MAGIC {
        return Ok(std::borrow::Cow::Borrowed(bytes));
    }
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let mut out = Vec::with_capacity(len);
    flate2::read::ZlibDecoder::new(&bytes[8..]).read_to_end(&mut out)?;
    if out.len() != len {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "packed file: wrong unpacked length"));
    }
    Ok(std::borrow::Cow::Owned(out))
}

/// Cells per side of a LOD square (the game's level-4 terrain chunks and object blocks).
pub const LOD_CELLS: i32 = 4;

/// Reads little endian values from the front of a slice.
struct Take<'a>(&'a [u8]);

impl<'a> Take<'a> {
    fn bytes(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "cooked cell: cut short"))?;
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
}

fn bad(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.to_string())
}

impl CookedCell {
    /// Puts batches of their own, each with its vertices and its levels' indices, into pages,
    /// in the order given. A page has the first level of all its batches, then the second and
    /// so on: batches of one look that are seen together are one range, so one draw.
    pub fn add_batches(&mut self, batches: impl IntoIterator<Item = (Batch, Vec<u8>, [Vec<u16>; 4])>) {
        // The open page's batches: where each is, its first vertex, its levels.
        let mut open: Vec<(usize, u16, [Vec<u16>; 4])> = Vec::new();
        for (mut b, vertices, levels) in batches {
            let n = vertices.len() / VERTEX_BYTES;
            if self.pages.last().is_none_or(|p| p.vertex_count() + n > PAGE_VERTICES) || (open.is_empty() && !self.batches.is_empty()) {
                self.close_page(&mut open);
                self.pages.push(Page::default());
            }
            b.page = (self.pages.len() - 1) as u16;
            let page = self.pages.last_mut().unwrap();
            open.push((self.batches.len(), page.vertex_count() as u16, levels));
            page.vertices.extend_from_slice(&vertices);
            self.batches.push(b);
        }
        self.close_page(&mut open);
    }

    fn close_page(&mut self, open: &mut Vec<(usize, u16, [Vec<u16>; 4])>) {
        let Some(page) = self.pages.last_mut() else { return };
        for l in 0..4 {
            for (i, base, levels) in open.iter() {
                let indices = &levels[l];
                let lods = &mut self.batches[*i].lods;
                lods[l] = if l > 0 && indices.is_empty() {
                    lods[l - 1]
                } else {
                    let first = page.indices.len() as u32;
                    page.indices.extend(indices.iter().map(|i| base + i));
                    Span { first, count: indices.len() as u32 }
                };
            }
        }
        open.clear();
    }

    /// The file bytes of this cell, packed: the head as it is, then what is alike side by side
    /// (the vertices in columns, the indices as differences).
    pub fn to_packed(&self) -> io::Result<Vec<u8>> {
        let mut w = Vec::new();
        w.extend_from_slice(MAGIC);
        w.extend_from_slice(&self.world.to_le_bytes());
        w.extend_from_slice(&self.grid.0.to_le_bytes());
        w.extend_from_slice(&self.grid.1.to_le_bytes());
        self.origin.iter().for_each(|o| w.extend_from_slice(&o.to_le_bytes()));
        w.extend_from_slice(&(self.textures.len() as u32).to_le_bytes());
        for t in &self.textures {
            w.extend_from_slice(&(t.len() as u16).to_le_bytes());
            w.extend_from_slice(t.as_bytes());
        }
        let mut runs = Vec::new();
        match &self.heights {
            Some(h) if h.len() == LAND_VERTS => {
                w.push(1);
                runs.push((w.len(), 0));
                h.iter().for_each(|v| w.extend_from_slice(&v.to_le_bytes()));
                runs.push((LAND_VERTS * 4, 4));
            }
            _ => {
                w.push(0);
                runs.push((w.len(), 0));
            }
        }
        let at = w.len();
        w.extend_from_slice(&(self.pages.len() as u32).to_le_bytes());
        for p in &self.pages {
            w.extend_from_slice(&(p.vertex_count() as u32).to_le_bytes());
            w.extend_from_slice(&(p.indices.len() as u32).to_le_bytes());
        }
        w.extend_from_slice(&(self.batches.len() as u32).to_le_bytes());
        runs.push((w.len() - at, 0));
        for b in &self.batches {
            w.extend_from_slice(&b.texture.to_le_bytes());
            w.extend_from_slice(&[b.alpha as u8, b.alpha_ref, b.tier as u8, b.cell, b.two_sided as u8 | (b.unlit as u8) << 1, b.uv_exp]);
            w.extend_from_slice(&(b.page as u32 | (b.emit as u32) << 16).to_le_bytes());
            b.center.iter().chain([&b.radius]).for_each(|v| w.extend_from_slice(&v.to_le_bytes()));
            for l in b.lods {
                w.extend_from_slice(&l.first.to_le_bytes());
                w.extend_from_slice(&l.count.to_le_bytes());
            }
        }
        runs.push((self.batches.len() * BATCH_BYTES, BATCH_BYTES as u32));
        for p in &self.pages {
            w.extend_from_slice(&p.vertices);
            runs.push((p.vertices.len(), VERTEX_BYTES as u32));
        }
        for p in &self.pages {
            p.indices.iter().for_each(|i| w.extend_from_slice(&i.to_le_bytes()));
            runs.push((p.indices.len() * 2, codec::INDICES));
        }
        Ok(codec::pack_runs(&w, &runs))
    }

    /// Reads a cooked file's bytes, packed or not.
    ///
    /// A packed one's pages are undone each into its own memory: undone whole first, the biggest
    /// rooms (30 MiB) took two blocks as long as themselves besides.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<CookedCell> {
        match codec::Runs::open(bytes)? {
            Some(runs) => Self::from_runs(runs),
            None => Self::from_raw(&unpack(bytes)?),
        }
    }

    /// From the runs `to_packed` made: the front's three (four with land), then a run of vertices
    /// for each page, then one of indices for each.
    fn from_runs(mut runs: codec::Runs<'_>) -> io::Result<CookedCell> {
        let (mut cell, counts) = Self::front_of(&mut runs)?;
        for &c in &counts {
            cell.pages.push(Page { vertices: Self::vertices_of(&mut runs, c)?, indices: Vec::new() });
        }
        for (p, &c) in cell.pages.iter_mut().zip(&counts) {
            p.indices = Self::indices_of(&mut runs, c)?;
        }
        Ok(cell)
    }

    /// A packed cell's all but its pages, how many vertices and indices each of those has, and
    /// the rest of the file to go on with ([`Self::vertices_of`] for each page, then
    /// [`Self::indices_of`] for each). None for a file not packed by runs.
    pub fn open_paged(bytes: &[u8]) -> io::Result<Option<(CookedCell, Vec<(usize, usize)>, codec::Paused)>> {
        let Some(mut runs) = codec::Runs::open(bytes)? else { return Ok(None) };
        let (cell, counts) = Self::front_of(&mut runs)?;
        Ok(Some((cell, counts, codec::Paused::new(runs))))
    }

    /// The next page's vertices, `count` its numbers of vertices and indices.
    pub fn vertices_of(runs: &mut codec::Runs<'_>, count: (usize, usize)) -> io::Result<Vec<u8>> {
        let mut vertices = Vec::with_capacity(count.0 * VERTEX_BYTES);
        runs.read(&mut vertices)?;
        if vertices.len() != count.0 * VERTEX_BYTES { Err(bad("cooked cell: not its runs")) } else { Ok(vertices) }
    }

    /// The next page's indices, after all the vertices.
    pub fn indices_of(runs: &mut codec::Runs<'_>, count: (usize, usize)) -> io::Result<Vec<u16>> {
        let indices = runs.read_indices()?;
        if indices.len() != count.1 { Err(bad("cooked cell: not its runs")) } else { Ok(indices) }
    }

    fn front_of(runs: &mut codec::Runs<'_>) -> io::Result<(CookedCell, Vec<(usize, usize)>)> {
        let pages = runs.left().checked_sub(3).ok_or_else(|| bad("cooked cell: cut short"))? / 2;
        let mut front = Vec::new();
        while runs.left() > pages * 2 {
            runs.read(&mut front)?;
        }
        let mut r = Take(&front);
        let (cell, counts) = Self::read_front(&mut r)?;
        if counts.len() != pages || !r.0.is_empty() {
            return Err(bad("cooked cell: not its runs"));
        }
        Ok((cell, counts))
    }

    fn from_raw(raw: &[u8]) -> io::Result<CookedCell> {
        let mut r = Take(raw);
        let (mut cell, counts) = Self::read_front(&mut r)?;
        for c in &counts {
            cell.pages.push(Page { vertices: r.bytes(c.0 * VERTEX_BYTES)?.to_vec(), indices: Vec::new() });
        }
        for (p, c) in cell.pages.iter_mut().zip(&counts) {
            p.indices = r.bytes(c.1.saturating_mul(2))?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        }
        Ok(cell)
    }

    /// All but the pages, and how many vertices and indices each has.
    fn read_front(r: &mut Take) -> io::Result<(CookedCell, Vec<(usize, usize)>)> {
        let mut cell = CookedCell::read_head(r)?;
        if r.u8()? == 1 {
            cell.heights = Some(r.bytes(LAND_VERTS * 4)?.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect());
        }
        let n = r.u32()? as usize;
        let mut counts = Vec::new();
        for _ in 0..n {
            counts.push((r.u32()? as usize, r.u32()? as usize));
        }
        if counts.iter().any(|c| c.0 > PAGE_VERTICES) {
            return Err(bad("cooked cell: page too big"));
        }
        for _ in 0..r.u32()? {
            let texture = r.u16()?;
            let alpha = match r.u8()? {
                1 => AlphaKind::Test,
                2 => AlphaKind::Blend,
                3 => AlphaKind::Add,
                4 => AlphaKind::Multiply,
                _ => AlphaKind::Opaque,
            };
            let (alpha_ref, tier, cell_index) = (r.u8()?, Tier::from_u8(r.u8()?), r.u8()?);
            let (seen, uv_exp, place) = (r.u8()?, r.u8()?, r.u32()?);
            let (page, emit) = (place as u16, (place >> 16) as u16);
            let center = [r.f32()?, r.f32()?, r.f32()?];
            let radius = r.f32()?;
            let mut lods = [Span::default(); 4];
            for l in &mut lods {
                *l = Span { first: r.u32()?, count: r.u32()? };
                let end = l.first.checked_add(l.count).ok_or_else(|| bad("cooked cell: batch out of its page"))? as usize;
                if counts.get(page as usize).is_none_or(|c| end > c.1) {
                    return Err(bad("cooked cell: batch out of its page"));
                }
            }
            cell.batches.push(Batch { texture, alpha, alpha_ref, tier, cell: cell_index, two_sided: seen & 1 != 0, unlit: seen & 2 != 0, emit, lies: 0, uv_exp, center, radius, page, lods });
        }
        Ok((cell, counts))
    }

    /// The names of the textures a cooked file (its bytes) uses.
    pub fn texture_names(bytes: &[u8]) -> io::Result<Vec<String>> {
        if let Some(mut runs) = codec::Runs::open(bytes)? {
            // The first run has them: no more than that is unpacked.
            let mut front = Vec::new();
            runs.read(&mut front)?;
            return Ok(CookedCell::read_head(&mut Take(&front))?.textures);
        }
        let raw = unpack(bytes)?;
        Ok(CookedCell::read_head(&mut Take(&raw))?.textures)
    }

    /// The part before the heights, pages and batches.
    fn read_head(r: &mut Take) -> io::Result<CookedCell> {
        let magic = r.bytes(4)?;
        if magic == b"NVC1" {
            return Err(bad("a cell of an earlier cook: run the cooker again"));
        }
        if magic != MAGIC {
            return Err(bad("not a cooked cell"));
        }
        let world = r.u32()?;
        let grid = (r.u32()? as i32, r.u32()? as i32);
        let origin = [r.f32()?, r.f32()?, r.f32()?];
        let mut textures = Vec::new();
        for _ in 0..r.u32()? {
            let n = r.u16()? as usize;
            textures.push(String::from_utf8(r.bytes(n)?.to_vec()).map_err(|_| bad("texture name"))?);
        }
        Ok(CookedCell { world, grid, origin, textures, ..Default::default() })
    }
}

/// A batch in the file.
const BATCH_BYTES: usize = 60;

/// Folder of the cooked textures inside the cooked folder.
pub const TEXTURE_DIR: &str = "textures";

/// A cooked texture's file under the cooked folder: `textures/<first two letters>/<name>`.
/// Spread over up to 256 folders because opening a file in a folder of thousands is slow on
/// the Vita's memory card (Doc Mitchell's 146 textures took 19.6 s to read from one folder of
/// 2,188 files the first time, 1.8 s once cached).
pub fn texture_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let shard = name.get(..2).unwrap_or("00");
    dir.join(TEXTURE_DIR).join(shard).join(name)
}

/// A cooked texture's bytes (a DDS file, or stored for the GPU: `gputex`): from the texture pack when there is one (`texpak`, made by
/// `nvv-texpak`), else from its loose file (`texture_path`).
pub fn read_texture(dir: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    if let Some(b) = texpak::prefetched_texture(name) {
        return Some(b);
    }
    read_plain_texture(dir, name)
}

/// [`read_texture`] from the card, whatever was read ahead.
pub fn read_plain_texture(dir: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    let pack = texpak::pack(dir);
    let packed = pack.as_ref().and_then(|p| p.shared(p.entry(name)?));
    if packed.is_none() && pack.is_some_and(|p| p.is_gone(name)) {
        return None;
    }
    unpack_shared(packed.or_else(|| files::read(texture_path(dir, name)).ok().map(Into::into))?)
}

/// A texture file's bytes, unpacked when it is packed.
pub fn unpack_shared(b: std::sync::Arc<Vec<u8>>) -> Option<Vec<u8>> {
    if let std::borrow::Cow::Owned(raw) = unpack(&b).ok()? {
        return Some(raw);
    }
    Some(std::sync::Arc::unwrap_or_clone(b))
}

/// [`read_texture`] of several, those that lie beside each other in one read; in `names`' order.
pub fn read_textures(dir: &std::path::Path, names: &[String]) -> Vec<Option<Vec<u8>>> {
    let mut out: Vec<Option<Vec<u8>>> = names.iter().map(|_| None).collect();
    if let Some(p) = texpak::pack(dir) {
        let mut found: Vec<(texpak::Entry, usize)> = names.iter().enumerate().filter_map(|(i, n)| Some((p.entry(n)?, i))).filter(|(e, _)| !p.kept(*e)).collect();
        found.sort_unstable_by_key(|(e, _)| (e.part, e.offset));
        found.dedup_by_key(|(e, _)| e.key);
        let entries: Vec<texpak::Entry> = found.iter().map(|f| f.0).collect();
        for run in texpak::runs(&entries) {
            for (b, (_, i)) in p.read_run(&entries[run.clone()]).into_iter().flatten().zip(&found[run]) {
                out[*i] = unpack_shared(b);
            }
        }
    }
    for (b, n) in out.iter_mut().zip(names) {
        if b.is_none() {
            *b = read_texture(dir, n);
        }
    }
    out
}

pub mod bc1;
pub mod again;
pub mod codec;
pub mod dark;
/// What a tool of the cooker is given: its own words, whether it is a program of its own or a part of the one that has
/// them all (`<cooker> --tool <name> ...`).
pub fn tool_args() -> Vec<String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--tool") {
        args.drain(..args.len().min(2));
    }
    args
}

pub mod datapack;
pub mod files;
pub mod fine;
pub mod lists;
pub mod lying;
pub mod falloff;
pub mod gputex;
pub mod keep;
pub mod small;
pub mod wanted;
pub mod worldpak;
pub mod actors;
pub mod blastfx;
pub mod cjk;
pub mod text;
pub mod words;
pub mod collision;
pub mod imposters;
pub mod interiors;
pub mod loose;
pub mod looks;
pub mod objects;
pub mod parts;
pub mod nav;
pub mod seams;
pub mod sky;
pub mod emittance;
pub mod table;
pub mod texpak;
pub mod thin;
pub mod voice_times;
pub mod lips;
pub mod face;
pub mod water;
pub mod whole;
pub mod worlds;

#[cfg(test)]
mod released;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trip() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let p = pack(&data);
        assert!(p.len() < data.len() / 4);
        assert_eq!(&unpack(&p).unwrap()[..], &data[..]);
        assert_eq!(&unpack(&data).unwrap()[..], &data[..]); // unpacked files pass through
    }

    fn batch(tier: Tier) -> Batch {
        Batch {
            texture: 0,
            alpha: AlphaKind::Test,
            alpha_ref: 128,
            tier,
            cell: 7,
            two_sided: true,
            unlit: true,
            lies: 0,
            emit: 300,
            uv_exp: 2,
            center: [1.0, 2.0, 3.0],
            radius: 9.0,
            page: 0,
            lods: Default::default(),
        }
    }

    #[test]
    fn round_trip() {
        let mut v = Vec::new();
        for z in 0..4 {
            pack_vertex(&mut v, [1.0, -2.5, 300.0 + z as f32], [0.0, 0.0, -1.0], [0.25, 4.0], 0, [1, 2, 3, 4]);
        }
        let mut cell = CookedCell {
            world: 0xDA726,
            grid: (-18, 0),
            origin: [-73728.0, 0.0, 8000.0],
            textures: vec!["abc.dds".into()],
            heights: Some((0..LAND_VERTS).map(|h| h as f32 * 1.5).collect()),
            ..Default::default()
        };
        cell.add_batches([
            (batch(Tier::Small), v.clone(), [vec![0, 1, 2, 1, 2, 3], vec![], vec![0, 1, 3], vec![]]),
            (batch(Tier::Large), v.clone(), [vec![2, 1, 3], vec![], vec![], vec![]]),
        ]);
        let (a, b) = (cell.batches[0].lods, cell.batches[1].lods);
        assert_eq!(a, [Span { first: 0, count: 6 }, Span { first: 0, count: 6 }, Span { first: 9, count: 3 }, Span { first: 9, count: 3 }]);
        // The first levels of both side by side.
        assert_eq!(b, [Span { first: 6, count: 3 }; 4]);
        assert_eq!(cell.pages[0].indices[6..9], [6, 5, 7]);
        let bytes = cell.to_packed().unwrap();
        assert_eq!(CookedCell::from_bytes(&bytes).unwrap(), cell);
        assert_eq!(by_pages(&bytes), cell);
        assert_eq!(CookedCell::from_bytes(&unpack(&bytes).unwrap()).unwrap(), cell);
        // Cut short or bent, it is an error, not a crash.
        let raw = unpack(&bytes).unwrap().to_vec();
        for n in 0..raw.len() {
            assert!(CookedCell::from_bytes(&raw[..n]).is_err());
        }
        cell.batches[1].lods[2].count = 40;
        assert!(CookedCell::from_bytes(&cell.to_packed().unwrap()).is_err());

        assert_eq!(v.len(), 4 * VERTEX_BYTES);
        assert_eq!(i16::from_le_bytes([v[0], v[1]]), 2); // 1.0 / 0.5
        assert_eq!(i16::from_le_bytes([v[UV_AT], v[UV_AT + 1]]), 512);
        assert_eq!(v[COLOR_AT..VERTEX_BYTES], [1, 2, 3, 4]);
    }

    /// The cell of `bytes`, unpacked a page at a time and put down between.
    fn by_pages(bytes: &[u8]) -> CookedCell {
        let (mut cell, counts, mut rest) = CookedCell::open_paged(bytes).unwrap().unwrap();
        for &c in &counts {
            let mut runs = rest.resume(bytes).unwrap();
            cell.pages.push(Page { vertices: CookedCell::vertices_of(&mut runs, c).unwrap(), indices: Vec::new() });
            rest = codec::Paused::new(runs);
        }
        for (k, &c) in counts.iter().enumerate() {
            let mut runs = rest.resume(bytes).unwrap();
            cell.pages[k].indices = CookedCell::indices_of(&mut runs, c).unwrap();
            rest = codec::Paused::new(runs);
        }
        cell
    }

    /// NVV_COOKED: every room of the cook comes the same in pieces as whole; tells the biggest.
    #[test]
    #[ignore]
    fn every_room_in_pieces_is_the_room() {
        let dir = std::path::PathBuf::from(std::env::var("NVV_COOKED").unwrap());
        let (mut rooms, mut whole, mut piece) = (0, (0, 0), 0);
        for l in std::fs::read_to_string(dir.join("interiors/interiors.txt")).unwrap().lines() {
            let mut w = l.split(' ');
            let (Some("interior"), Some(id)) = (w.next(), w.next().and_then(|w| u32::from_str_radix(w, 16).ok())) else { continue };
            let Some(bytes) = worldpak::read(&dir, &dir.join("interiors").join(interiors::file_name(id))) else { continue };
            let cell = by_pages(&bytes);
            assert!(cell == CookedCell::from_bytes(&bytes).unwrap(), "{id:08X}");
            rooms += 1;
            whole = whole.max((cell.pages.iter().map(|p| p.vertices.len() + p.indices.len() * 2).sum::<usize>(), id));
            piece = cell.pages.iter().map(|p| p.vertices.len().max(p.indices.len() * 2)).fold(piece, usize::max);
        }
        println!("{rooms} rooms; the biggest {:08X} {:.1} MiB whole, the biggest piece {:.1} MiB", whole.1, whole.0 as f32 / 1048576.0, piece as f32 / 1048576.0);
        assert!(rooms > 300);
    }

    #[test]
    fn a_full_page_is_followed_by_another() {
        let mut cell = CookedCell::default();
        let big = || (batch(Tier::Large), vec![0; 40_000 * VERTEX_BYTES], [vec![0u16, 1, 39_999], vec![], vec![], vec![]]);
        cell.add_batches([big(), big()]);
        assert_eq!((cell.pages.len(), cell.batches[0].page, cell.batches[1].page), (2, 0, 1));
        assert_eq!(cell.pages[1].indices, [0, 1, 39_999]);
    }

    #[test]
    fn wide_texture_coordinates_get_a_coarser_step() {
        assert_eq!((uv_exp_for(15.0), uv_exp_for(16.0), uv_exp_for(100.0)), (0, 1, 3));
    }
}
