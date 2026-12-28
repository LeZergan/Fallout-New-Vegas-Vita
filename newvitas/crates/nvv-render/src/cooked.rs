//! Cooked cells on the GPU.
//!
//! - [`CookedScene`]: a fixed block loaded at once (PC preview, tests).
//! - [`CookedWorld`]: cells streamed around the camera. A worker reads and parses a cell file
//!   and the textures it names that are not loaded yet; the main thread (the only one allowed to
//!   call GL) uploads batches under a time budget per frame; cells beyond the unload ring are
//!   freed.
//!
//! Drawing culls per batch (frustum and distance by tier: small, medium, large).

use crate::packed::{Look, Page};
use crate::{Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::{dark, AlphaKind, CookedCell, Span, Tier};
use nvv_mesh::Alpha;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

#[cfg(feature = "plan-trace")]
#[path = "plan_trace.rs"]
pub mod plan_trace;

pub struct Batch {
    look: Look,
    page: u16,
    lods: [Span; 4],
    pub tier: Tier,
    /// The cooked batch's cell byte (LOD squares: the cell of an object block segment).
    pub cell: u8,
    pub center: Vec3,
    pub radius: f32,
    /// The level it was last drawn at ([`steady`]).
    level: std::sync::atomic::AtomicU8,
}

/// No level yet: not drawn before.
pub(crate) const NO_LEVEL: u8 = 0xFF;
/// So much farther off than where a level begins it is taken by what was finer until then.
const LEVEL_MARGIN: f32 = 1.15;

/// The level of detail for the distance `away`, by `level_at`, of what was last drawn at `was`:
/// a finer one at once, a coarser one only past a margin [design]. By the distance alone, what
/// stood about where a level begins changed its shape back and forth with every step the player
/// took or breathed: clothes, plants and flat pieces flashed (the user's Vita, 2026-12-27).
pub(crate) fn steady(was: u8, away: f32, level_at: impl Fn(f32) -> usize) -> usize {
    let now = level_at(away);
    if was == NO_LEVEL || now <= was as usize { now } else { level_at(away / LEVEL_MARGIN).max(was as usize) }
}

/// When a batch is drawn, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    /// Opaque objects, then the terrain: the GPU shades only what shows.
    Objects,
    Terrain,
    /// Alpha-tested objects, over the depth already laid down.
    Cutout,
    TerrainLayers,
    Blended,
}

impl Pass {
    fn of(b: &nvv_cooked::Batch) -> Pass {
        match (b.tier, b.alpha) {
            (Tier::TerrainBase, _) => Pass::Terrain,
            (Tier::TerrainLayer, _) => Pass::TerrainLayers,
            (_, AlphaKind::Opaque) if b.alpha_ref != nvv_cooked::SOLID_CUTOUT => Pass::Objects,
            (_, AlphaKind::Opaque | AlphaKind::Test) => Pass::Cutout,
            (_, AlphaKind::Blend | AlphaKind::Add | AlphaKind::Multiply) => Pass::Blended,
        }
    }
}

pub struct Cell {
    pub grid: (i32, i32),
    pub matrix: Mat4,
    pages: Vec<Page>,
    /// In drawing order, those of each pass together.
    pub batches: Vec<Batch>,
    passes: [std::ops::Range<usize>; 5],
    /// Each pass's batches all lie in this sphere (centre, radius; a radius below 0 for a
    /// pass with none): a pass wholly out of view or reach is passed over without asking
    /// each of its batches (the whole map's horizon walked batch by batch held 2.5 ms of
    /// the Vita's frame, 2026-12-16).
    bounds: [(Vec3, f32); 5],
    /// Unique texture slots retained by this cell (released when the cell is freed).
    tex_ids: Vec<usize>,
    /// Vertex + index bytes uploaded for this cell.
    pub gpu_bytes: usize,
    heights: Option<std::sync::Arc<Vec<f32>>>,
    /// Since when it comes in over its distant look, or goes; the share shown.
    born: Option<Instant>,
    share: f32,
    /// Whether it is to be drawn in full, not as it looks from afar ([`in_full`]).
    shown: bool,
}

/// A cell come in fades in over this, seconds.
const CELL_FADE: f32 = 0.8;

/// The share of that time a patch of the cell (1,024 units, [`Batch::cell`]) takes, each at its own.
const PATCH_FADE: f32 = 0.25;

/// How much of patch `cell` shows of a cell that is `share` in. Patch by patch, for what dissolves is drawn
/// pixel by pixel whatever lies before it: with a whole cell dissolving at once, one after another as one ran
/// through Jacobstown, the Vita's graphics chip fell under 25 fps where it does 45 standing still (cost11, 2026-12-28).
fn patch_share(share: f32, cell: u8) -> f32 {
    let turn = (cell as u32 * 7 % 16) as f32 / 16.0;
    ((share * (1.0 + PATCH_FADE) - turn) / PATCH_FADE).clamp(0.0, 1.0)
}

#[derive(Default, Clone, Debug)]
pub struct CookedStats {
    pub cells: usize,
    pub cells_missing: usize,
    pub batches: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub file_bytes: usize,
    pub textures: usize,
    pub textures_missing: usize,
    pub texture_bytes: usize,
    pub ms: f32,
}

/// Where cooked cells live: `<dir>/cells/*.nvc`, `<dir>/tex/*.dds`.
pub fn available(dir: &Path) -> bool {
    nvv_cooked::worldpak::has(dir, nvv_cooked::EXTERIOR_DIR) && nvv_cooked::files::is_dir(dir.join(nvv_cooked::TEXTURE_DIR))
}

fn to_alpha(b: &nvv_cooked::Batch) -> Alpha {
    match b.alpha {
        AlphaKind::Opaque => Alpha::Opaque,
        AlphaKind::Test => Alpha::Test(b.alpha_ref),
        AlphaKind::Blend => Alpha::Blend,
        AlphaKind::Add => Alpha::Add,
        AlphaKind::Multiply => Alpha::Multiply,
    }
}

/// Uploads a texture file already read (falling back to disk if evicted between read and
/// upload, or marks it missing); returns its index.
fn texture_from(r: &mut Renderer, dir: &Path, name: &str, data: Option<&[u8]>, streamed: bool, st: &mut CookedStats) -> Option<usize> {
    let known = if streamed { r.textures.lookup_shared(name) } else { r.textures.lookup(name) };
    if let Some(known) = known {
        return known;
    }
    // On the frame's own thread: with no memory for it now it is not there now, and the next to want it asks again. The game
    // ended here, after the worker that was to read it had died for the same want (Vita, hourq-s44, 2026-12-28).
    let read = || nvv_cooked::read_texture(dir, name);
    let fallback = if data.is_some() {
        None
    } else {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
            Ok(b) => b,
            Err(_) => return None,
        }
    };
    let bytes = data.or(fallback.as_deref());
    match bytes {
        Some(bytes) => {
            let before = r.textures.bytes;
            let id = if streamed {
                r.textures.load_dds_streamed(&r.gl, name, bytes, 0)
            } else {
                r.textures.load_dds(&r.gl, name, bytes, 0)
            };
            match id {
                Some(_) => {
                    st.textures += 1;
                    st.texture_bytes += r.textures.bytes.saturating_sub(before);
                }
                None => st.textures_missing += 1,
            }
            id
        }
        None => {
            r.textures.mark_missing(name);
            st.textures_missing += 1;
            None
        }
    }
}

fn retain_cell_textures(r: &mut Renderer, ids: &[Option<usize>]) -> Vec<usize> {
    let mut retained: Vec<usize> = ids.iter().flatten().copied().collect();
    retained.sort_unstable();
    retained.dedup();
    for &id in &retained {
        r.textures.retain(id);
    }
    retained
}

fn free_cell(r: &mut Renderer, cell: Cell) {
    for p in cell.pages {
        r.delete_page(p);
    }
    for id in cell.tex_ids {
        r.textures.release(id);
    }
}

/// How long a unit of a cooked cell is: the horizon's are longer.
fn unit_of(cooked: &CookedCell) -> f32 {
    if cooked.world & nvv_cooked::HORIZON != 0 { nvv_cooked::HORIZON_SCALE } else { 1.0 }
}

fn new_cell(cooked: &CookedCell) -> Cell {
    Cell {
        grid: cooked.grid,
        matrix: Mat4::from_translation(Vec3::from(cooked.origin)) * Mat4::from_scale(Vec3::splat(nvv_cooked::POS_SCALE * unit_of(cooked))),
        pages: Vec::with_capacity(cooked.pages.len()),
        batches: Vec::new(),
        passes: Default::default(),
        bounds: [(Vec3::ZERO, -1.0); 5],
        tex_ids: Vec::new(),
        gpu_bytes: 0,
        heights: cooked.heights.clone().map(std::sync::Arc::new),
        born: None,
        shown: true,
        share: 1.0,
    }
}

/// Copied to the GPU at once, at most: about a third of a millisecond on the Vita.
const SLICE: usize = 128 * 1024;

/// Uploads the next slice of a cell's pages; `at` is how far the open page is. False once
/// all are there.
fn upload_slice(r: &mut Renderer, cell: &mut Cell, cooked: &mut CookedCell, at: &mut usize) -> bool {
    loop {
        // The open page is the last one made.
        let open = cell.pages.len().checked_sub(1);
        if let Some((page, data)) = open.map(|i| (&cell.pages[i], &mut cooked.pages[i])) {
            let (vertices, indices) = (data.vertices.len(), data.indices.len() * 2);
            if *at < vertices + indices {
                let (bytes, from) = if *at < vertices { (&data.vertices[..], *at) } else { (crate::index_bytes(&data.indices), *at - vertices) };
                let slice = &bytes[from..(from + SLICE).min(bytes.len())];
                r.fill_page(page, *at >= vertices, from, slice);
                *at += slice.len();
                return true;
            }
            // On the GPU: the heap has it back.
            *data = Default::default();
        }
        let Some(next) = cooked.pages.get(cell.pages.len()) else { return false };
        let (vertices, indices) = (next.vertices.len(), next.indices.len() * 2);
        let made = r.create_page(vertices, indices).or_else(|_| {
            // Once more after what nothing uses has made room.
            r.textures.prune_all_unused(&r.gl);
            r.textures.no_room = false;
            r.create_page(vertices, indices)
        });
        let Ok(page) = made else {
            // No room for it: what it holds is not drawn.
            let lost = cell.pages.len() as u16;
            cooked.batches.retain(|b| b.page < lost);
            return false;
        };
        cell.pages.push(page);
        cell.gpu_bytes += vertices + indices;
        *at = 0;
    }
}

/// The cell's batches, once its textures and pages are there.
fn place_batches(cell: &mut Cell, cooked: &CookedCell, tex_ids: &[Option<usize>], st: &mut CookedStats) {
    let (origin, unit) = (Vec3::from(cooked.origin), unit_of(cooked));
    let mut order: Vec<&nvv_cooked::Batch> = cooked.batches.iter().collect();
    order.sort_by_key(|b| Pass::of(b) as u8); // as they are in the file already
    for (pass, range) in cell.passes.iter_mut().enumerate() {
        let at = |p: usize| order.partition_point(|b| (Pass::of(b) as usize) < p);
        *range = at(pass)..at(pass + 1);
    }
    for b in order {
        st.batches += 1;
        st.triangles += b.triangles();
        let look = Look {
            texture: tex_ids.get(b.texture as usize).copied().flatten(),
            alpha: to_alpha(b),
            two_sided: b.two_sided,
            layer: b.tier == Tier::TerrainLayer,
            unlit: b.unlit,
            emit: b.emit,
            lies: b.lies,
            falloff: if matches!(b.alpha, AlphaKind::Blend | AlphaKind::Add | AlphaKind::Multiply) { b.alpha_ref } else { 0 },
            uv_scale: b.uv_scale(),
        };
        cell.batches.push(Batch { look, page: b.page, lods: b.lods, tier: b.tier, cell: b.cell, center: origin + Vec3::from(b.center) * unit, radius: b.radius * unit, level: NO_LEVEL.into() });
    }
    cell.bounds = std::array::from_fn(|p| enclosing(&cell.batches[cell.passes[p].clone()]));
}

/// A sphere round the batches' spheres (radius below 0 for none).
fn enclosing(batches: &[Batch]) -> (Vec3, f32) {
    if batches.is_empty() {
        return (Vec3::ZERO, -1.0);
    }
    let c = batches.iter().map(|b| b.center).sum::<Vec3>() / batches.len() as f32;
    (c, batches.iter().map(|b| b.center.distance(c) + b.radius).fold(0.0, f32::max))
}

/// A cell with its textures loaded already, uploaded whole.
fn upload_whole(r: &mut Renderer, mut cooked: CookedCell, tex_ids: &[Option<usize>], st: &mut CookedStats) -> Cell {
    let mut cell = new_cell(&cooked);
    st.vertices += cooked.pages.iter().map(|p| p.vertex_count()).sum::<usize>();
    let mut at = 0;
    while upload_slice(r, &mut cell, &mut cooked, &mut at) {}
    place_batches(&mut cell, &cooked, tex_ids, st);
    cell
}

#[derive(Default)]
pub struct CookedScene {
    pub cells: Vec<Cell>,
    pub stats: CookedStats,
}

impl CookedScene {
    pub fn load(r: &mut Renderer, dir: &Path, world: u32, centre: (i32, i32), radius: i32) -> CookedScene {
        let t = Instant::now();
        let mut scene = CookedScene::default();
        let mut st = CookedStats::default();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let grid = (centre.0 + dx, centre.1 + dy);
                let Some(load) = read_cell(dir, world, grid, None) else {
                    st.cells_missing += 1;
                    continue;
                };
                st.file_bytes += load.file_bytes;
                let tex_ids: Vec<Option<usize>> = load
                    .cooked
                    .textures
                    .iter()
                    .map(|n| {
                        let data = load.textures.iter().find(|(name, _)| name == n).and_then(|(_, d)| d.get()).and_then(|d| d.as_deref());
                        texture_from(r, dir, n, data, false, &mut st)
                    })
                    .collect();
                st.cells += 1;
                scene.cells.push(upload_whole(r, load.cooked, &tex_ids, &mut st));
            }
        }
        st.ms = t.elapsed().as_secs_f32() * 1000.0;
        scene.stats = st;
        scene
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        height_in(self.cells.iter(), x, y)
    }

    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4], small_distance: f32) {
        draw_cells(self.cells.iter(), r, viewproj, camera, light, clear, small_distance);
    }

    /// A cooked interior (`interiors/<FormID>.nvc`), read and uploaded whole on this thread;
    /// None when it has no file.
    pub fn load_interior(r: &mut Renderer, dir: &Path, cell: u32) -> Option<CookedScene> {
        let t = Instant::now();
        let bytes = nvv_cooked::worldpak::read(dir, &dir.join("interiors").join(nvv_cooked::interiors::file_name(cell)))?;
        let cooked = CookedCell::from_bytes(&bytes).ok()?;
        let mut st = CookedStats { file_bytes: bytes.len(), ..Default::default() };
        let tex_ids: Vec<Option<usize>> = cooked
            .textures
            .iter()
            .map(|n| {
                if let Some(known) = r.textures.lookup_shared(n) {
                    return known;
                }
                let data = nvv_cooked::read_texture(dir, n);
                texture_from(r, dir, n, data.as_deref(), true, &mut st)
            })
            .collect();
        let retained = retain_cell_textures(r, &tex_ids);
        let mut c = upload_whole(r, cooked, &tex_ids, &mut st);
        c.tex_ids = retained;
        st.cells = 1;
        st.ms = t.elapsed().as_secs_f32() * 1000.0;
        Some(CookedScene { cells: vec![c], stats: st })
    }

    /// GPU bytes of the scene's vertex and index buffers.
    pub fn gpu_bytes(&self) -> usize {
        self.cells.iter().map(|c| c.gpu_bytes).sum()
    }

    /// Frees the scene's buffers and releases its streamed textures.
    pub fn free(self, r: &mut Renderer) {
        for c in self.cells {
            free_cell(r, c);
        }
        r.textures.prune(&r.gl, r.textures.budget_now());
    }
}

/// A texture file's bytes (None: no such file), shared by the cells read at the same time.
#[derive(Default)]
pub struct SharedFile {
    bytes: OnceLock<Option<Vec<u8>>>,
    /// Somebody reads it, and will fill it in before doing anything else.
    claimed: AtomicBool,
}

impl SharedFile {
    pub fn get(&self) -> Option<&Option<Vec<u8>>> {
        self.bytes.get()
    }
}

pub type TextureFile = Arc<SharedFile>;

/// The texture files being read or waiting to be uploaded, so that neighbouring cells (which
/// share most of their textures) read each file once. An entry lives as long as a load holds it.
type InFlight = HashMap<(PathBuf, String), Weak<SharedFile>>;

/// The shared file of texture `name`, read or not yet.
fn in_flight(dir: &Path, name: &str) -> TextureFile {
    static FILES: OnceLock<Mutex<InFlight>> = OnceLock::new();
    let mut files = FILES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let key = (dir.to_path_buf(), name.to_string());
    if let Some(f) = files.get(&key).and_then(Weak::upgrade) {
        return f;
    }
    if files.len() >= 512 {
        files.retain(|_, f| f.strong_count() > 0);
    }
    let f = TextureFile::default();
    files.insert(key, Arc::downgrade(&f));
    f
}

/// A cell file and the texture files it names, read off the main thread.
pub struct CellLoad {
    pub grid: (i32, i32),
    pub cooked: CookedCell,
    /// (name, bytes) for textures not known to be loaded when the read started.
    pub textures: Vec<(String, TextureFile)>,
    pub file_bytes: usize,
    pub read_ms: f32,
    /// A room that comes in pieces: what is still to come of it.
    pieces: Option<Box<Pieces>>,
}

/// A room's file read a piece at a time: its textures some at once, then its pages one after
/// the other. Read whole, the biggest rooms' 17 to 30 MiB of pages and all their textures lay in
/// the heap beside the place just left, and it ran out at the door of Vault 11's lower level
/// (Vita3K run168, 2026-12-23).
struct Pieces {
    bytes: Arc<Vec<u8>>,
    /// None once damaged.
    file: Option<nvv_cooked::codec::Paused>,
    /// Each page's numbers of vertices and indices.
    counts: Arc<[(usize, usize)]>,
    /// How many of the pages' vertices, then indices, were read.
    read: usize,
    /// Textures still to be read, as they lie in the pack.
    names: Vec<String>,
    glow: Glow,
}

/// A room whose pages are larger than this gets the GPU without the land outside.
const ROOM_WITH_LAND: usize = 16 << 20;

/// What pages of these numbers of vertices and indices take on the GPU.
fn pages_bytes(counts: &[(usize, usize)]) -> usize {
    counts.iter().map(|c| c.0 * nvv_cooked::VERTEX_BYTES + c.1 * 2).sum()
}

enum Piece {
    Textures(Vec<(String, TextureFile)>),
    Vertices(Vec<u8>),
    /// With the spans of its glows that are shorter now, by the old ones ([`Glow`]).
    Indices(Vec<u16>, Vec<([Span; 4], [Span; 4])>),
}

/// The glows of a room worth looking through for what adds nothing (`nvv_cooked::dark`).
#[derive(Default)]
struct Glow {
    batches: Vec<nvv_cooked::Batch>,
    /// All the room's textures, for the batches' numbers.
    textures: Vec<String>,
    /// The texture places of the pages that have such glows, until their indices are there.
    places: HashMap<usize, Vec<[i16; 2]>>,
}

impl Glow {
    fn of(cell: &CookedCell) -> Glow {
        let batches: Vec<_> = cell.batches.iter().filter(|b| dark::worth(b)).cloned().collect();
        let textures = if batches.is_empty() { Vec::new() } else { cell.textures.clone() };
        Glow { batches, textures, places: HashMap::new() }
    }

    fn vertices(&mut self, page: usize, data: &[u8]) {
        if self.batches.iter().any(|b| b.page as usize == page) {
            self.places.insert(page, dark::places(data));
        }
    }

    fn indices(&mut self, dir: &Path, page: usize, data: &mut [u16]) -> Vec<([Span; 4], [Span; 4])> {
        let Some(places) = self.places.remove(&page) else { return Vec::new() };
        let mut shorter = Vec::new();
        for b in self.batches.iter().filter(|b| b.page as usize == page) {
            if let Some(lit) = self.textures.get(b.texture as usize).and_then(|n| lit_of(dir, n, None)) {
                shorter.push((b.lods, dark::leave_out(b, &lit, &places, data)));
            }
        }
        shorter
    }
}

/// Where the glow texture `name` is lit, kept for the next place that has it. `file`: its bytes
/// when they are at hand.
fn lit_of(dir: &Path, name: &str, file: Option<&[u8]>) -> Option<Arc<dark::Lit>> {
    /// Half a KiB each for the common 256 by 256 texels.
    const KEPT: usize = 256;
    static LIT: Mutex<Option<HashMap<String, Option<Arc<dark::Lit>>>>> = Mutex::new(None);
    let kept = || LIT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = kept().get_or_insert_default().get(name) {
        return l.clone();
    }
    let lit = match file {
        Some(b) => dark::Lit::of_stored(b),
        None => nvv_cooked::read_texture(dir, name).and_then(|b| dark::Lit::of_stored(&b)),
    }
    .map(Arc::new);
    let mut kept = kept();
    let all = kept.get_or_insert_default();
    if all.len() >= KEPT {
        all.clear();
    }
    all.insert(name.to_string(), lit.clone());
    lit
}

/// Textures read at once for a room that comes in pieces.
const PIECE_TEXTURES: usize = 16;
/// Pieces read and not uploaded yet, at most (one more may be on its way).
const PIECES_WAITING: usize = 2;

impl Pieces {
    /// Whether nothing is to come any more.
    fn over(&self) -> bool {
        self.names.is_empty() && (self.file.is_none() || self.read >= self.counts.len() * 2)
    }

    /// Last to be read first, by their places in the pack.
    fn order(&mut self, dir: &Path) {
        let pack = nvv_cooked::texpak::pack(dir);
        self.names.sort_by_cached_key(|n| std::cmp::Reverse(pack.as_ref().and_then(|p| p.entry(n)).map(|e| (e.part, e.offset))));
    }

    /// The next piece (any thread); None when the file is damaged or over.
    fn next(&mut self, dir: &Path) -> Option<Piece> {
        if !self.names.is_empty() {
            let from = self.names.len().saturating_sub(PIECE_TEXTURES);
            let files = read_textures(dir, self.names.split_off(from));
            for b in &self.glow.batches {
                let name = self.glow.textures.get(b.texture as usize);
                if let Some((n, bytes)) = files.iter().find(|f| Some(&f.0) == name).and_then(|(n, f)| Some((n, f.get()?.as_deref()?))) {
                    lit_of(dir, n, Some(bytes));
                }
            }
            return Some(Piece::Textures(files));
        }
        let pages = self.counts.len();
        let count = *self.counts.get(self.read % pages.max(1)).filter(|_| self.read < pages * 2)?;
        let mut runs = self.file.take()?.resume(&self.bytes).ok()?;
        let piece = if self.read < pages {
            let data = CookedCell::vertices_of(&mut runs, count).ok()?;
            self.glow.vertices(self.read, &data);
            Piece::Vertices(data)
        } else {
            let mut data = CookedCell::indices_of(&mut runs, count).ok()?;
            let shorter = self.glow.indices(dir, self.read - pages, &mut data);
            Piece::Indices(data, shorter)
        };
        self.file = Some(nvv_cooked::codec::Paused::new(runs));
        self.read += 1;
        Some(piece)
    }
}

/// As [`read_path`] for a room: all but its pages, which come after it with its textures
/// ([`Pieces`]).
fn read_room(dir: &Path, path: &Path, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    let t = Instant::now();
    let bytes = nvv_cooked::worldpak::shared(dir, path)?;
    let Some((mut cooked, counts, file)) = CookedCell::open_paged(&bytes).ok()? else { return read_path(dir, path, grid, known) };
    nvv_cooked::lying::mark(dir, path, &mut cooked.batches);
    let names: Vec<String> = {
        let known = known.map(|k| k.lock().unwrap_or_else(|e| e.into_inner()));
        cooked.textures.iter().filter(|n| !known.as_ref().is_some_and(|k| k.contains(*n))).cloned().collect()
    };
    let file_bytes = bytes.len();
    let glow = Glow::of(&cooked);
    let mut pieces = Box::new(Pieces { bytes, file: Some(file), counts: counts.into(), read: 0, names, glow });
    pieces.order(dir);
    Some(CellLoad { grid, cooked, textures: Vec::new(), file_bytes, read_ms: t.elapsed().as_secs_f32() * 1000.0, pieces: Some(pieces) })
}

/// Reads and parses one cooked cell; None when there is no file for it (or it is damaged).
pub fn read_cell(dir: &Path, world: u32, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    read_in(dir, nvv_cooked::EXTERIOR_DIR, world, grid, known)
}

/// As [`read_cell`], from a sub-folder of the cooked folder (`cells` or `lod`).
pub fn read_in(dir: &Path, sub: &str, world: u32, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    read_path(dir, &nvv_cooked::cell_path(dir, sub, world, grid), grid, known)
}

/// Texture files are read by this many threads at once: while one waits for the card, the
/// others unpack.
const TEXTURE_READERS: usize = 3;
/// A texture reader thread's stack: a file read and a Vec, far below the 2 MiB default.
const READER_STACK: usize = 128 * 1024;

/// Reads texture files, in the order they lie in the pack, those beside each other in one
/// read. What another load is reading already is waited for, not read again.
fn read_textures(dir: &Path, mut names: Vec<String>) -> Vec<(String, TextureFile)> {
    names.sort_unstable();
    names.dedup();
    let files: Vec<(String, TextureFile)> = names.into_iter().map(|n| { let f = in_flight(dir, &n); (n, f) }).collect();
    let mine = Mine(files.iter().filter(|(_, f)| !f.claimed.swap(true, Ordering::AcqRel)).collect());
    // Those the card is asked for, by their places; the others are in memory or loose.
    let pack = nvv_cooked::texpak::pack(dir);
    let mut asked: Vec<(nvv_cooked::texpak::Entry, &TextureFile)> = Vec::new();
    let mut others: Vec<&(String, TextureFile)> = Vec::new();
    for &f in &mine.0 {
        match pack.as_ref().and_then(|p| p.entry(&f.0).filter(|e| !p.kept(*e))) {
            Some(e) => asked.push((e, &f.1)),
            None => others.push(f),
        }
    }
    asked.sort_unstable_by_key(|(e, _)| (e.part, e.offset));
    let entries: Vec<nvv_cooked::texpak::Entry> = asked.iter().map(|a| a.0).collect();
    let runs = nvv_cooked::texpak::runs(&entries);
    let (next_run, next_other) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let read = || {
        while let Some(run) = runs.get(next_run.fetch_add(1, Ordering::Relaxed)) {
            let got = pack.as_ref().and_then(|p| p.read_run(&entries[run.clone()]));
            let mut got = got.into_iter().flatten();
            for (_, f) in &asked[run.clone()] {
                let b = got.next().and_then(nvv_cooked::unpack_shared);
                let _ = f.bytes.set(b);
            }
        }
        while let Some((n, f)) = others.get(next_other.fetch_add(1, Ordering::Relaxed)) {
            let _ = f.bytes.set(nvv_cooked::read_texture(dir, n));
        }
    };
    if mine.0.len() < 8 {
        read();
    } else {
        // The readers on small stacks (a file read needs little), and read here alone when no
        // thread can be made: three cells read at once made nine threads with the default
        // 2 MiB stacks, more than the Vita had left at boot, and the failed thread aborted
        // the run (crash dump 2026-11-29 19:08).
        std::thread::scope(|s| {
            for _ in 1..TEXTURE_READERS {
                let _ = std::thread::Builder::new().name("nv_texread".into()).stack_size(READER_STACK).spawn_scoped(s, || {
                    crate::par::background_thread();
                    read()
                });
            }
            read();
        });
    }
    drop(mine);
    for (_, f) in &files {
        f.bytes.wait();
    }
    files
}

/// The files a read has claimed. However it ends, each has its bytes or none: another load may wait for them.
struct Mine<'a>(Vec<&'a (String, TextureFile)>);

impl Drop for Mine<'_> {
    fn drop(&mut self) {
        for (_, f) in &self.0 {
            let _ = f.bytes.set(None);
        }
    }
}

#[cfg(test)]
mod mine_tests {
    use super::*;

    #[test]
    fn a_read_that_dies_leaves_nobody_waiting_for_its_files() {
        let files: Vec<(String, TextureFile)> = ["a", "b"].map(|n| (n.to_string(), TextureFile::default())).into();
        let _ = files[0].1.bytes.set(Some(vec![1]));
        let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _mine = Mine(files.iter().collect());
            panic!("no memory");
        }));
        assert!(died.is_err());
        assert_eq!((files[0].1.bytes.wait(), files[1].1.bytes.wait()), (&Some(vec![1]), &None));
    }
}

/// Reads one cooked file of `dir/sub` and the textures it names that are not `known`.
fn read_path(dir: &Path, path: &Path, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    let t = Instant::now();
    let bytes = nvv_cooked::worldpak::shared(dir, path)?;
    let mut cooked = CookedCell::from_bytes(&bytes).ok()?;
    nvv_cooked::lying::mark(dir, path, &mut cooked.batches);
    if path.starts_with(dir.join(nvv_cooked::EXTERIOR_DIR)) {
        nvv_cooked::seams::add(dir, &mut cooked);
    }
    let names: Vec<String> = {
        let known = known.map(|k| k.lock().unwrap_or_else(|e| e.into_inner()));
        cooked.textures.iter().filter(|n| !known.as_ref().is_some_and(|k| k.contains(*n))).cloned().collect()
    };
    let textures = read_textures(dir, names);
    let CookedCell { batches, textures: all, pages, .. } = &mut cooked;
    dark::leave_out_all(batches, all, pages, |n| lit_of(dir, n, textures.iter().find(|t| t.0 == n).and_then(|t| t.1.get()?.as_deref())));
    Some(CellLoad { grid, cooked, textures, file_bytes: bytes.len(), read_ms: t.elapsed().as_secs_f32() * 1000.0, pieces: None })
}

#[derive(Default, Clone, Debug)]
pub struct StreamStats {
    pub resident: usize,
    pub resident_gpu_bytes: usize,
    pub loaded: usize,
    pub unloaded: usize,
    pub requested: usize,
    pub missing: usize,
    pub read_ms_max: f32,
    /// Longest time spent uploading in one frame since the last `take_frame_stats`.
    pub upload_ms_max: f32,
    pub queued: usize,
    pub totals: CookedStats,
}

struct Uploading {
    load: CellLoad,
    cell: Cell,
    /// The cell's textures uploaded so far, in the file's order.
    tex_ids: Vec<Option<usize>>,
    /// How far the page being uploaded is, bytes.
    at: usize,
    /// Of a room in pieces: those read, the first to be uploaded next.
    pieces: VecDeque<Piece>,
    /// The room's pages' numbers of vertices and indices; None for a cell read whole.
    counts: Option<Arc<[(usize, usize)]>>,
    /// The page the next piece of indices is for.
    indexed: usize,
    /// A worker reads the next piece (`load.pieces` is with it).
    reading: bool,
    /// There was no room for a page: it and those after it are left out.
    full: bool,
    /// Room was asked for (`TextureCache::no_room`): what finds none again is left out.
    asked: bool,
}

/// Uploads the next bit of a room in pieces, within a slice: true when something was done, false
/// when a piece is waited for.
fn upload_piece(r: &mut Renderer, dir: &Path, u: &mut Uploading, st: &mut CookedStats) -> bool {
    let done = match u.pieces.front_mut() {
        None => return false,
        Some(Piece::Textures(list)) => {
            if let Some((name, file)) = list.pop() {
                let id = texture_from(r, dir, &name, file.get().and_then(|d| d.as_deref()), true, st);
                if id.is_none() && r.textures.no_room && !u.asked {
                    u.asked = true;
                    list.push((name, file));
                    return false;
                }
                // Held from now on: nothing may evict it before the room is whole.
                if let Some(id) = id.filter(|id| !u.cell.tex_ids.contains(id)) {
                    r.textures.retain(id);
                    u.cell.tex_ids.push(id);
                }
            }
            list.is_empty()
        }
        Some(Piece::Vertices(_)) if u.full => true,
        Some(Piece::Vertices(data)) => {
            if u.at == 0 {
                let indices = u.counts.as_ref().and_then(|c| c.get(u.cell.pages.len())).map_or(0, |c| c.1 * 2);
                let made = r.create_page(data.len(), indices);
                if made.is_err() && !u.asked {
                    // Once more after the land outside and what nothing uses made room.
                    u.asked = true;
                    return false;
                }
                let Ok(page) = made else {
                    // No room for it: what it and those after it hold is not drawn.
                    let lost = u.cell.pages.len() as u16;
                    u.load.cooked.batches.retain(|b| b.page < lost);
                    u.full = true;
                    u.pieces.pop_front();
                    return true;
                };
                st.vertices += data.len() / nvv_cooked::VERTEX_BYTES;
                u.cell.gpu_bytes += data.len() + indices;
                u.cell.pages.push(page);
            }
            let slice = &data[u.at..(u.at + SLICE).min(data.len())];
            if let Some(page) = u.cell.pages.last() {
                r.fill_page(page, false, u.at, slice);
            }
            u.at += slice.len();
            u.at >= data.len()
        }
        Some(Piece::Indices(data, shorter)) => {
            let page = u.indexed as u16;
            for (was, now) in shorter.drain(..) {
                for b in u.load.cooked.batches.iter_mut().filter(|b| b.page == page && b.lods == was) {
                    b.lods = now;
                }
            }
            let bytes = crate::index_bytes(data);
            let slice = &bytes[u.at..(u.at + SLICE).min(bytes.len())];
            if let Some(page) = u.cell.pages.get(u.indexed) {
                r.fill_page(page, true, u.at, slice);
            }
            u.at += slice.len();
            let done = u.at >= bytes.len();
            u.indexed += usize::from(done);
            done
        }
    };
    if done {
        u.at = 0;
        u.pieces.pop_front();
    }
    true
}

/// The places read into memory ahead of need (`nvv_cooked::keep`), on a worker, one at a time and
/// only while nothing needed now waits for the card.
#[derive(Default)]
struct Ahead {
    /// The places read since `at`; asked for again after [`AHEAD_AGAIN`], as what is kept changes.
    done: HashSet<(i32, i32)>,
    since: Option<Instant>,
    busy: Arc<AtomicBool>,
    /// A cell is wanted now: what reads ahead stops.
    hurry: Arc<AtomicBool>,
}

/// After how long a place read ahead is looked at again, seconds (kept, it costs no read).
const AHEAD_AGAIN: f32 = 30.0;
/// How many of the cells beyond those loaded are read ahead.
const AHEAD_CELLS: usize = 6;

/// How far ahead of a moving camera cells are asked for, seconds: twice what a
/// dense cell takes from the memory card to the screen, so that a runner's next cells are in
/// most of a cell before they were (no more of them at once: [`kept`]).
const LOOK_AHEAD: f32 = 9.0;
/// A jump, not a movement (units per second; a running player does about 400).
const JUMP_SPEED: f32 = 20_000.0;

/// The camera's smoothed speed over the ground, for asking for cells before it is there.
#[derive(Default)]
struct Motion {
    last: Option<(Vec3, Instant)>,
    velocity: glam::Vec2,
}

impl Motion {
    fn step(&mut self, camera: Vec3, now: Instant) {
        if let Some((p, t)) = self.last {
            let dt = now.duration_since(t).as_secs_f32();
            if dt <= 0.0 {
                return;
            }
            let v = (camera - p).truncate() / dt;
            if v.length() > JUMP_SPEED || dt > 1.0 {
                self.velocity = glam::Vec2::ZERO;
            } else {
                self.velocity += (v - self.velocity) * (dt / 0.5).min(1.0);
            }
        }
        self.last = Some((camera, now));
    }

    /// Where the camera will be, at most one grid step (`size` units) away.
    fn ahead(&self, camera: Vec3, size: f32) -> Vec3 {
        camera + (self.velocity * LOOK_AHEAD).clamp_length_max(size).extend(0.0)
    }
}

/// The south-west cell of the square of `step` cells holding `cell`, squares being counted
/// from cell `from`.
fn square_of(cell: (i32, i32), step: i32, from: (i32, i32)) -> (i32, i32) {
    let on = |v: i32, from: i32| (v - from).div_euclid(step) * step + from;
    (on(cell.0, from.0), on(cell.1, from.1))
}

fn ring(a: (i32, i32), b: (i32, i32), step: i32) -> i32 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs()) / step
}

/// Whether a loaded square stays: inside the unload ring of where the camera is, and, unless
/// it is wanted there now, of where it is going. Walking on, the squares behind make room for
/// those ahead, so no more are loaded at once than without looking ahead.
fn kept(g: (i32, i32), centre: (i32, i32), ahead: (i32, i32), step: i32, radius: i32, unload: i32) -> bool {
    let d = ring(g, centre, step);
    d <= radius || (d <= unload && ring(g, ahead, step) <= unload)
}

/// The loaded squares that are neither around the camera nor where it is going.
fn left_behind<'a>(loaded: impl Iterator<Item = &'a (i32, i32)>, wanted: &[(i32, i32)]) -> Vec<(i32, i32)> {
    loaded.copied().filter(|g| !wanted.contains(g)).collect()
}

/// As much of the land's geometry as is drawn in full at once, bytes: what lies around the camera always is, the
/// squares loaded ahead or left behind only within this, and else as they look from afar. In Jacobstown's forest
/// nine squares are 39 MiB and the Vita's graphics chip draws them in 21 ms; the sixteen there after a run,
/// 54 MiB, took it past 33 (cost11, 2026-12-28). In the wasteland sixteen are under it.
const FULL_BYTES: usize = 40 << 20;

/// The squares of `cells` (with their bytes) to draw in full, `order` being the ones wanted, the nearest first.
fn in_full(mut cells: Vec<((i32, i32), usize)>, centre: (i32, i32), order: &[(i32, i32)], step: i32, radius: i32, bytes: usize) -> Vec<(i32, i32)> {
    let beside = |g: (i32, i32)| ring(g, centre, step).saturating_sub(radius).max(0);
    let rank = |g: (i32, i32)| order.iter().position(|o| *o == g).unwrap_or(order.len());
    cells.sort_by_key(|c| (beside(c.0) > 0, rank(c.0), beside(c.0), c.0));
    let mut sum = 0;
    cells.retain(|c| {
        let fits = beside(c.0) == 0 || sum + c.1 <= bytes;
        sum += if fits { c.1 } else { 0 };
        fits
    });
    cells.into_iter().map(|c| c.0).collect()
}

/// The squares to have: those around the camera first, then those around where it is going;
/// each nearest first to `p`, the place it is going.
fn wanted_squares(centre: (i32, i32), ahead: (i32, i32), p: Vec3, step: i32, radius: i32) -> Vec<(i32, i32)> {
    let around = |c: (i32, i32)| (-radius..=radius).flat_map(move |dy| (-radius..=radius).map(move |dx| (c.0 + dx * step, c.1 + dy * step)));
    let size = step as f32 * 4096.0;
    let far = |g: (i32, i32)| {
        let mid = glam::Vec2::new(g.0 as f32, g.1 as f32) * 4096.0 + size / 2.0;
        mid.distance_squared(p.truncate())
    };
    let mut all: Vec<(i32, i32)> = around(centre).collect();
    if ahead != centre {
        all.extend(around(ahead).filter(|g| ring(*g, centre, step) > radius));
    }
    all.sort_by(|a, b| (ring(*a, centre, step) > radius).cmp(&(ring(*b, centre, step) > radius)).then(far(*a).total_cmp(&far(*b))).then(a.cmp(b)));
    all
}

pub struct StreamConfig {
    /// Cells kept loaded around the camera's cell (1 = 3×3).
    pub radius: i32,
    /// Cells are freed beyond this ring (radius + 1 avoids loading back and forth on a border).
    pub unload_radius: i32,
    /// Time the main thread may spend uploading per frame.
    pub upload_budget_ms: f32,
    /// Cells read but not uploaded yet, at most (they wait in the heap: a dense cell is ~8 MiB).
    pub max_in_flight: usize,
}

/// What a streamed world holds: exterior cells, or the game's distant LOD squares (4 × 4 cells).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cells,
    Lod,
    /// The blocks of the horizon, all of them (`nvv_cooked::HORIZON`).
    Horizon,
    /// One interior cell (its file under `interiors/`), streamed like a cell at grid (0, 0).
    Interior(u32),
}

impl Kind {
    /// Cells per grid step.
    fn step(self) -> i32 {
        match self {
            Kind::Cells | Kind::Interior(_) => 1,
            Kind::Lod => nvv_cooked::LOD_CELLS,
            Kind::Horizon => nvv_cooked::HORIZON_CELLS,
        }
    }
    fn folder(self) -> &'static str {
        match self {
            Kind::Cells => nvv_cooked::EXTERIOR_DIR,
            Kind::Lod | Kind::Horizon => nvv_cooked::DISTANT_DIR,
            Kind::Interior(_) => "interiors",
        }
    }
}

/// What stands in for places seen from far off (`nvv_cooked::imposters`), a file each.
struct Imposters {
    areas: Vec<nvv_cooked::imposters::Area>,
    /// Those the region the camera is in shows.
    at: Vec<(u32, CookedWorld)>,
}

impl Imposters {
    fn update(&mut self, dir: &Path, r: &mut Renderer, camera: Vec3, budget: f32, idle: bool, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        let shown = nvv_cooked::imposters::shown(&self.areas, camera.x, camera.y);
        self.at.retain_mut(|(id, w)| {
            let stays = shown.contains(id);
            if !stays {
                w.clear(r);
            }
            stays
        });
        for id in shown {
            if !self.at.iter().any(|a| a.0 == id) {
                self.at.push((id, CookedWorld::new_interior(dir, id, StreamConfig { radius: 0, unload_radius: 0, upload_budget_ms: budget, max_in_flight: 1 })));
            }
        }
        // One after the other, behind the cells.
        if let Some((_, w)) = self.at.iter_mut().find(|(_, w)| !w.settled(camera)).filter(|_| idle) {
            w.set_upload_budget(budget);
            w.update(r, camera, spawn);
        }
    }

    fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.at.iter().flat_map(|(_, w)| w.cells.values())
    }
}

pub struct CookedWorld {
    dir: PathBuf,
    world: u32,
    kind: Kind,
    cfg: StreamConfig,
    cells: HashMap<(i32, i32), Cell>,
    pending: HashSet<(i32, i32)>,
    missing: HashSet<(i32, i32)>,
    again: nvv_cooked::again::Again<(i32, i32)>,
    known_textures: Arc<Mutex<HashSet<String>>>,
    tx: Sender<((i32, i32), Option<CellLoad>)>,
    rx: Receiver<((i32, i32), Option<CellLoad>)>,
    queue: VecDeque<CellLoad>,
    uploading: Option<Uploading>,
    /// The pieces of a room (`Pieces`), each with what is still to come.
    piece_tx: Sender<(Box<Pieces>, Option<Piece>)>,
    piece_rx: Receiver<(Box<Pieces>, Option<Piece>)>,
    motion: Motion,
    reads_ahead: Ahead,
    /// Behind a loading picture: nothing beyond the place is read ahead, its people wait for
    /// the card.
    pub loading: bool,
    /// The GPU has little room left: a cell that comes in takes the place of those left behind
    /// ([`left_behind`]), which else stay for a player who turns round.
    pub tight: bool,
    settled_grids: Option<((i32, i32), (i32, i32))>,
    /// What freed cells still hold on the GPU, given back within the frame's budget.
    dying: Vec<Cell>,
    pub stats: StreamStats,
    /// Past the distant squares, the rest of the land; whether all of it is in.
    horizon: Option<Box<CookedWorld>>,
    /// What the player's region shows from far off.
    imposters: Option<Imposters>,
    whole: bool,
    /// How far the grid stands from whole multiples of its step, in cells ([`Self::new_lod`]).
    from: (i32, i32),
}

impl CookedWorld {
    pub fn new(dir: &Path, world: u32, cfg: StreamConfig) -> CookedWorld {
        let areas = nvv_cooked::imposters::load(dir, world);
        let imposters = (!areas.is_empty()).then(|| Imposters { areas, at: Vec::new() });
        CookedWorld { imposters, ..CookedWorld::with_kind(dir, world, cfg, Kind::Cells) }
    }

    /// One interior, read on a worker and uploaded within the frame budget like a cell
    /// (`cfg.radius` 0). Draw it with [`Self::draw`]; [`Self::settled`] says when it is in.
    pub fn new_interior(dir: &Path, cell: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, 0, cfg, Kind::Interior(cell))
    }

    /// Streams the distant LOD squares (`lod/`); `cfg.radius` counts squares.
    /// `from`: how far the squares stand from whole multiples of their size, in cells
    /// (`nvv_cooked::worlds::load_distant`; 0 in the Mojave).
    pub fn new_lod(dir: &Path, world: u32, from: (i32, i32), cfg: StreamConfig) -> CookedWorld {
        // Every block from wherever the camera is: a worldspace is 8 of them across.
        let all = StreamConfig { radius: 8, unload_radius: 8, upload_budget_ms: cfg.upload_budget_ms, max_in_flight: 4 };
        let horizon = CookedWorld::with_kind(dir, world | nvv_cooked::HORIZON, all, Kind::Horizon);
        CookedWorld { from, horizon: Some(Box::new(horizon)), ..CookedWorld::with_kind(dir, world, cfg, Kind::Lod) }
    }

    fn with_kind(dir: &Path, world: u32, cfg: StreamConfig, kind: Kind) -> CookedWorld {
        let (tx, rx) = channel();
        let (piece_tx, piece_rx) = channel();
        CookedWorld {
            dir: dir.to_path_buf(),
            world,
            kind,
            cfg,
            cells: HashMap::new(),
            pending: HashSet::new(),
            missing: HashSet::new(),
            again: Default::default(),
            known_textures: Arc::new(Mutex::new(HashSet::new())),
            tx,
            rx,
            queue: VecDeque::new(),
            uploading: None,
            piece_tx,
            piece_rx,
            motion: Motion::default(),
            reads_ahead: Ahead::default(),
            loading: false,
            tight: false,
            settled_grids: None,
            dying: Vec::new(),
            stats: StreamStats::default(),
            horizon: None,
            imposters: None,
            whole: false,
            from: (0, 0),
        }
    }

    pub fn grid_of(p: Vec3) -> (i32, i32) {
        ((p.x / 4096.0).floor() as i32, (p.y / 4096.0).floor() as i32)
    }

    /// The grid key of the square (or cell) holding `p`: its south-west cell.
    fn key_of(&self, p: Vec3) -> (i32, i32) {
        if let Kind::Interior(_) = self.kind {
            return (0, 0);
        }
        square_of(Self::grid_of(p), self.kind.step(), self.from)
    }

    /// Cells loaded (for LOD: the main world's), as grid keys.
    pub fn loaded(&self) -> impl Iterator<Item = &(i32, i32)> {
        self.cells.keys()
    }

    pub fn is_loaded(&self, g: (i32, i32)) -> bool {
        self.cells.contains_key(&g)
    }

    /// Frees every loaded cell and drops queued reads (reads still running are dropped when
    /// they come back far from the camera). Streaming starts again on the next `update`.
    pub fn clear(&mut self, r: &mut Renderer) {
        if let Some(h) = &mut self.horizon {
            h.clear(r);
        }
        if let Some(i) = &mut self.imposters {
            i.at.drain(..).for_each(|(_, mut w)| w.clear(r));
        }
        self.whole = false;
        self.settled_grids = None;
        for (_, cell) in self.cells.drain() {
            free_cell(r, cell);
            self.stats.unloaded += 1;
        }
        if let Some(u) = self.uploading.take() {
            free_cell(r, u.cell);
        }
        for cell in self.dying.drain(..) {
            free_cell(r, cell);
        }
        self.motion = Motion::default();
        self.queue.clear();
        self.stats.resident = 0;
        self.stats.resident_gpu_bytes = 0;
        r.textures.prune(&r.gl, r.textures.budget_now());
    }

    /// Time the main thread may spend uploading per frame from now on (more while a loading
    /// screen is up: nothing else needs the frame).
    pub fn set_upload_budget(&mut self, ms: f32) {
        self.cfg.upload_budget_ms = ms;
    }

    /// Whether a cell wanted is not in yet.
    pub fn busy(&self) -> bool {
        self.stats.queued > 0
    }

    /// Has a worker read the next piece of the room being uploaded, when few wait.
    fn feed(&mut self, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        let Some(u) = self.uploading.as_mut().filter(|u| !u.reading && u.pieces.len() < PIECES_WAITING) else { return };
        if u.load.pieces.as_ref().is_none_or(|p| p.over()) {
            return;
        }
        let Some(mut pieces) = u.load.pieces.take() else { return };
        u.reading = true;
        let (dir, tx) = (self.dir.clone(), self.piece_tx.clone());
        spawn(Box::new(move || {
            let next = nvv_cooked::again::tried(|| pieces.next(&dir)).flatten();
            if next.is_none() {
                (pieces.file, pieces.names) = (None, Vec::new());
            }
            let _ = tx.send((pieces, next));
        }));
    }

    /// Reads the nearest cell beyond those loaded into memory, toward where the camera goes.
    fn read_ahead(&mut self, centre: (i32, i32), going: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        let a = &mut self.reads_ahead;
        a.hurry.store(self.loading, Ordering::Relaxed);
        if self.loading || a.busy.load(Ordering::Acquire) {
            return;
        }
        if a.since.is_none_or(|t| t.elapsed().as_secs_f32() > AHEAD_AGAIN) {
            (a.since, a.done) = (Some(Instant::now()), HashSet::new());
        }
        let r = self.cfg.radius + 1;
        let next = wanted_squares(centre, centre, going, 1, r).into_iter().filter(|g| ring(*g, centre, 1) == r && !self.cells.contains_key(g)).take(AHEAD_CELLS);
        let Some(g) = next.into_iter().find(|g| !a.done.contains(g) && !self.missing.contains(g)) else { return };
        a.done.insert(g);
        a.busy.store(true, Ordering::Release);
        let (dir, world, known, busy, hurry) = (self.dir.clone(), self.world, self.known_textures.clone(), a.busy.clone(), a.hurry.clone());
        spawn(Box::new(move || {
            let loaded = |n: &str| known.lock().unwrap_or_else(|e| e.into_inner()).contains(n);
            let files = nvv_cooked::worldpak::cell_files(&dir, world, g);
            nvv_cooked::worldpak::place_ahead(&dir, &files, &loaded, &|| !hurry.load(Ordering::Relaxed));
            busy.store(false, Ordering::Release);
        }));
    }

    /// Requests, uploads (within the budget) and frees cells for a camera position.
    /// `spawn` runs a job on a worker thread.
    pub fn update(&mut self, r: &mut Renderer, camera: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        // Share the live resident set with TextureCache so workers skip only textures that are
        // currently resident and re-read any that were evicted.
        if !Arc::ptr_eq(&self.known_textures, &r.textures.resident_set()) {
            self.known_textures = r.textures.resident_set();
        }
        if let Some(i) = &mut self.imposters {
            i.update(&self.dir, r, camera, self.cfg.upload_budget_ms, self.stats.queued == 0, spawn);
        }
        for c in self.cells.values_mut() {
            c.fade(Instant::now());
        }
        let centre = self.key_of(camera);
        let st = self.kind.step();
        let mut tex_changed = false;

        // Look ahead where there is room between the load and the unload ring.
        self.motion.step(camera, Instant::now());
        let (radius, unload) = (self.cfg.radius, self.cfg.unload_radius);
        let looks = unload > radius && !matches!(self.kind, Kind::Interior(_));
        let going = if looks { self.motion.ahead(camera, st as f32 * 4096.0) } else { camera };
        let ahead = self.key_of(going);

        // Grid membership is independent of the exact camera position. Only
        // skip planning after an empty request scan with no work in flight.
        if self.settled_grids.take() == Some((centre, ahead)) {
            self.settled_grids = Some((centre, ahead));
            if self.kind == Kind::Cells && nvv_cooked::keep::budget() > 0 {
                self.read_ahead(centre, going, spawn);
            }
            if let Some(h) = self.horizon.as_mut().filter(|h| !h.whole) {
                h.update(r, camera, spawn);
                h.whole = h.settled(camera);
            }
            return;
        }

        // Free what is beyond the unload ring: out of the world now, off the GPU below.
        let far: Vec<(i32, i32)> = self.cells.keys().copied().filter(|&g| !kept(g, centre, ahead, st, radius, unload)).collect();
        for g in far {
            if let Some(cell) = self.cells.remove(&g) {
                self.dying.push(cell);
                self.stats.unloaded += 1;
            }
        }

        // Request what is missing.
        // Reuse the priority list during uploads. With no pending work
        // the old loop still sorted every square twice per frame.
        let order = wanted_squares(centre, ahead, going, st, radius);
        let in_flight = self.pending.len() + self.queue.len() + usize::from(self.uploading.is_some());
        let most = if nvv_cooked::keep::one_by_one() { self.cfg.max_in_flight.min(1) } else { self.cfg.max_in_flight };
        let room = most.saturating_sub(in_flight);
        let mut requests: Vec<(i32, i32)> = Vec::new();
        let now = Instant::now();
        for &g in &order {
            if requests.len() >= room {
                break;
            }
            let busy = self.uploading.as_ref().is_some_and(|u| u.load.grid == g) || self.queue.iter().any(|l| l.grid == g);
            if self.cells.contains_key(&g) || self.pending.contains(&g) || self.missing.contains(&g) || busy || self.again.waits(&g, now) {
                continue;
            }
            // One the pack lacks is known now, not a worker's turn later: most of the horizon's
            // 289 blocks are none, and asked for two at a time they held a new worldspace's
            // loading picture for ten seconds.
            if !matches!(self.kind, Kind::Interior(_)) && nvv_cooked::worldpak::lacks(&self.dir, &nvv_cooked::cell_path(&self.dir, self.kind.folder(), self.world, g)) {
                self.missing.insert(g);
                self.stats.missing += 1;
                continue;
            }
            requests.push(g);
        }
        if self.kind == Kind::Cells && nvv_cooked::keep::budget() > 0 {
            if in_flight == 0 && requests.is_empty() {
                self.read_ahead(centre, going, spawn);
            } else {
                self.reads_ahead.hurry.store(true, Ordering::Relaxed);
            }
        }
        if self.tight && (in_flight > 0 || !requests.is_empty()) {
            for g in left_behind(self.cells.keys(), &order) {
                if let Some(cell) = self.cells.remove(&g) {
                    self.dying.push(cell);
                    self.stats.unloaded += 1;
                }
            }
        }
        self.again.retain(|g| order.contains(g));
        if in_flight == 0 && requests.is_empty() && self.cfg.max_in_flight > 0 && self.again.is_empty() {
            self.settled_grids = Some((centre, ahead));
        }
        for g in requests {
            self.pending.insert(g);
            self.stats.requested += 1;
            let (dir, world, tx, known) = (self.dir.clone(), self.world, self.tx.clone(), self.known_textures.clone());
            let folder = self.kind.folder();
            let path = self.file(g);
            let (cell, room) = (self.kind == Kind::Cells, matches!(self.kind, Kind::Interior(_)));
            spawn(Box::new(move || {
                if cell && nvv_cooked::keep::budget() > 0 {
                    // With its collision and navmesh, which lie beside it and are asked for next.
                    nvv_cooked::worldpak::ahead(&dir, &nvv_cooked::worldpak::cell_files(&dir, world, g), &|| true);
                }
                let read = || if room { read_room(&dir, &path, g, Some(&known)) } else { read_path(&dir, &path, g, Some(&known)) };
                let load = nvv_cooked::again::tried(read).flatten();
                let _ = tx.send((g, load));
            }));
        }

        // Collect finished reads.
        while let Ok((g, load)) = self.rx.try_recv() {
            self.pending.remove(&g);
            match load {
                Some(mut l) => {
                    self.again.done(&g);
                    self.stats.read_ms_max = self.stats.read_ms_max.max(l.read_ms);
                    self.stats.totals.file_bytes += std::mem::take(&mut l.file_bytes);
                    self.queue.push_back(l);
                }
                None if nvv_cooked::worldpak::holds(&self.dir, &self.file(g)) && self.again.failed(g, Instant::now()) => {}
                None => {
                    self.missing.insert(g);
                    self.stats.missing += 1;
                }
            }
        }

        while let Ok((pieces, piece)) = self.piece_rx.try_recv() {
            if let Some(u) = self.uploading.as_mut().filter(|u| u.reading) {
                u.reading = false;
                u.pieces.extend(piece);
                u.load.pieces = Some(pieces);
            }
        }
        self.feed(spawn);

        // Within the budget: give back what freed cells held, then upload, a cell's textures
        // first, then its pages in slices. The clock is read after every texture and slice.
        let t = Instant::now();
        let budget = self.cfg.upload_budget_ms;
        while t.elapsed().as_secs_f32() * 1000.0 < budget {
            let Some(cell) = self.dying.last_mut() else { break };
            match cell.pages.pop() {
                Some(p) => r.delete_page(p),
                None => {
                    free_cell(r, self.dying.pop().unwrap());
                    tex_changed = true;
                }
            }
        }
        while t.elapsed().as_secs_f32() * 1000.0 < budget {
            if self.uploading.is_none() {
                // The queued cell wanted most; drop the ones the camera left behind.
                self.queue.retain(|l| kept(l.grid, centre, ahead, st, radius, unload));
                if self.queue.is_empty() { break; }
                let rank = |g: (i32, i32)| order.iter().position(|o| *o == g).unwrap_or(usize::MAX);
                let Some(i) = (0..self.queue.len()).min_by_key(|&i| rank(self.queue[i].grid)) else {
                    break;
                };
                let mut load = self.queue.remove(i).unwrap();
                // Textures on the GPU when the cell was read and evicted since: read again on
                // a worker, not here.
                let gone: Vec<String> = {
                    let coming = |n: &String| load.pieces.as_ref().is_some_and(|p| p.names.contains(n));
                    load.cooked.textures.iter().filter(|n| r.textures.lookup_shared(n).is_none() && !coming(n) && !load.textures.iter().any(|(name, _)| name == *n)).cloned().collect()
                };
                if let Some(p) = &mut load.pieces {
                    p.names.extend(gone);
                    p.order(&self.dir);
                    let mut cell = new_cell(&load.cooked);
                    // Those there already stay until the room is whole.
                    let there: Vec<Option<usize>> = load.cooked.textures.iter().map(|n| r.textures.lookup_shared(n).flatten()).collect();
                    cell.tex_ids = retain_cell_textures(r, &there);
                    let counts = Some(p.counts.clone());
                    // Too big for what is free: room is asked for before the first page, not once
                    // the GPU has none, which vitaGL waits 4 s to say (the Securitron vault, 2 MiB
                    // in its file and 23 on the GPU: 7.7 s to enter; Vita, 2026-12-25).
                    let big = pages_bytes(&p.counts) > ROOM_WITH_LAND;
                    r.textures.no_room |= big;
                    self.uploading = Some(Uploading { load, cell, tex_ids: Vec::new(), at: 0, pieces: VecDeque::new(), counts, indexed: 0, reading: false, full: false, asked: big });
                    self.feed(spawn);
                    continue;
                }
                if !gone.is_empty() {
                    self.pending.insert(load.grid);
                    let (dir, tx) = (self.dir.clone(), self.tx.clone());
                    spawn(Box::new(move || {
                        load.textures.extend(nvv_cooked::again::tried(|| read_textures(&dir, gone.clone())).unwrap_or_default());
                        let _ = tx.send((load.grid, Some(load)));
                    }));
                    continue;
                }
                let mut cell = new_cell(&load.cooked);
                // Those there already stay until the cell is whole: evicted while its others
                // came in, they were read again here, 20-190 ms on the main thread (Vita,
                // 2026-12-24).
                let there: Vec<Option<usize>> = load.cooked.textures.iter().map(|n| r.textures.lookup_shared(n).flatten()).collect();
                cell.tex_ids = retain_cell_textures(r, &there);
                let tex_ids = Vec::with_capacity(load.cooked.textures.len());
                self.uploading = Some(Uploading { load, cell, tex_ids, at: 0, pieces: VecDeque::new(), counts: None, indexed: 0, reading: false, full: false, asked: false });
                continue;
            }
            let u = self.uploading.as_mut().unwrap();
            if u.counts.is_some() {
                let some = upload_piece(r, &self.dir, u, &mut self.stats.totals);
                tex_changed |= some;
                if some {
                    continue;
                }
                if u.asked && r.textures.no_room {
                    break; // whoever draws the place makes room before the next frame
                }
                if u.reading || u.load.pieces.as_ref().is_some_and(|p| !p.over()) {
                    break; // the next piece is on its way
                }
                // All there but the list of its textures, which the pages' branch below ends with.
                (u.counts, u.at) = (None, usize::MAX);
                continue;
            }
            if let Some(name) = u.load.cooked.textures.get(u.tex_ids.len()) {
                let file = u.load.textures.iter().position(|(n, _)| n == name);
                let data = file.and_then(|i| u.load.textures[i].1.get()).and_then(|d| d.as_deref());
                let id = texture_from(r, &self.dir, name, data, true, &mut self.stats.totals);
                u.tex_ids.push(id);
                // Held from now on: nothing may evict it before the cell is whole.
                if let Some(id) = id.filter(|id| !u.cell.tex_ids.contains(id)) {
                    r.textures.retain(id);
                    u.cell.tex_ids.push(id);
                }
                // Its bytes are on the GPU: the heap has them back now, not with the cell.
                if let Some(i) = file {
                    u.load.textures.swap_remove(i);
                }
                tex_changed = true;
            } else if u.cell.pages.is_empty() && u.at == 0 {
                self.stats.totals.vertices += u.load.cooked.pages.iter().map(|p| p.vertex_count()).sum::<usize>();
                if !upload_slice(r, &mut u.cell, &mut u.load.cooked, &mut u.at) {
                    u.at = usize::MAX;
                }
            } else if u.at == usize::MAX || !upload_slice(r, &mut u.cell, &mut u.load.cooked, &mut u.at) {
                let mut done = self.uploading.take().unwrap();
                place_batches(&mut done.cell, &done.load.cooked, &done.tex_ids, &mut self.stats.totals);
                self.stats.totals.cells += 1;
                self.stats.loaded += 1;
                // Behind a loading picture nobody sees it come.
                if self.kind == Kind::Cells && budget < 10.0 {
                    (done.cell.shown, done.cell.share) = (false, 0.0);
                }
                self.cells.insert(done.cell.grid, done.cell);
            }
        }
        if self.kind == Kind::Cells {
            let shown = in_full(self.cells.values().map(|c| (c.grid, c.gpu_bytes)).collect(), centre, &order, st, radius, FULL_BYTES);
            for c in self.cells.values_mut() {
                c.show(shown.contains(&c.grid), budget < 10.0, Instant::now());
            }
        }
        self.feed(spawn);
        if tex_changed {
            r.textures.prune(&r.gl, r.textures.budget_now());
        }
        self.stats.upload_ms_max = self.stats.upload_ms_max.max(t.elapsed().as_secs_f32() * 1000.0);
        self.stats.resident = self.cells.len();
        self.stats.resident_gpu_bytes = self.cells.values().map(|c| c.gpu_bytes).sum();
        self.stats.queued = self.queue.len() + self.pending.len() + usize::from(self.uploading.is_some());

        // The horizon after the squares, until all of it is there.
        if let Some(h) = self.horizon.as_mut().filter(|h| self.stats.queued == 0 && !h.whole) {
            h.update(r, camera, spawn);
            h.whole = h.settled(camera);
        }
    }

    /// True when every wanted cell around `camera` is loaded (or has no file), and the horizon.
    pub fn settled(&self, camera: Vec3) -> bool {
        if self.horizon.as_ref().is_some_and(|h| !h.whole) {
            return false;
        }
        let c = self.key_of(camera);
        let st = self.kind.step();
        (-self.cfg.radius..=self.cfg.radius).all(|dy| {
            (-self.cfg.radius..=self.cfg.radius).all(|dx| {
                let g = (c.0 + dx * st, c.1 + dy * st);
                self.cells.contains_key(&g) || self.missing.contains(&g)
            })
        })
    }

    /// The textures of what stands within `reach` of `eye`, each with how far its nearest side is, into `out`.
    pub fn textures_near(&self, eye: Vec3, reach: f32, out: &mut Vec<(f32, usize)>) {
        for b in self.cells.values().flat_map(|c| &c.batches) {
            let far = (b.center.distance(eye) - b.radius).max(0.0);
            if let Some(t) = b.look.texture.filter(|_| far < reach) {
                out.push((far, t));
            }
        }
    }

    /// The cooked file of a square (or the room's).
    fn file(&self, g: (i32, i32)) -> PathBuf {
        match self.kind {
            Kind::Interior(cell) => self.dir.join(self.kind.folder()).join(nvv_cooked::interiors::file_name(cell)),
            _ => nvv_cooked::cell_path(&self.dir, self.kind.folder(), self.world, g),
        }
    }

    /// What [`Self::settled`] still waits for around `camera`, for the log.
    pub fn waits_for(&self, camera: Vec3) -> String {
        let (c, st) = (self.key_of(camera), self.kind.step());
        let order = wanted_squares(c, c, camera, st, self.cfg.radius);
        let out: Vec<(i32, i32)> = order.iter().copied().filter(|g| !self.cells.contains_key(g) && !self.missing.contains(g)).collect();
        let mut line = format!(
            "{} of {} squares out {:?} (reading {:?}, read {:?}, uploading {:?}, scan over {})",
            out.len(),
            order.len(),
            &out[..out.len().min(6)],
            self.pending,
            self.queue.iter().map(|l| l.grid).collect::<Vec<_>>(),
            self.uploading.as_ref().map(|u| (u.load.grid, u.tex_ids.len(), u.at)),
            self.settled_grids.is_some(),
        );
        if let Some(h) = self.horizon.as_ref().filter(|h| !h.whole) {
            line += &format!("; the horizon: {}", h.waits_for(camera));
        }
        line
    }

    /// Returns and resets the per-frame maxima (for a periodic report).
    pub fn take_frame_stats(&mut self) -> (f32, f32) {
        let r = (self.stats.upload_ms_max, self.stats.read_ms_max);
        self.stats.upload_ms_max = 0.0;
        self.stats.read_ms_max = 0.0;
        r
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        height_in(self.cells.values(), x, y)
    }

    /// The land's heights in the squares of the box `lo`..`hi`.
    pub fn heights_about(&self, lo: Vec3, hi: Vec3) -> Heights {
        Heights::about(self.cells.values(), lo, hi)
    }

    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4], small_distance: f32) {
        draw_cells(self.cells.values(), r, viewproj, camera, light, clear, small_distance);
    }
}

/// The near world and the distant LOD in one frame: near objects; LOD objects except the
/// segments of loaded cells; near terrain; LOD terrain sunk 2,000 units under the loaded cells
/// (NVForever's rule, layer3.md, done in the vertex shader); near terrain layers; near blends.
/// `object_far` limits the near world's large objects; the fog (and the LOD) reach `light.fog_far`.
#[allow(clippy::too_many_arguments)]
/// What is drawn around the cooked world besides its cells and LOD.
#[derive(Default)]
pub struct Environment<'a> {
    pub sky: Option<(&'a crate::sky::Sky, &'a crate::sky::SkyFrame)>,
    pub water: Option<&'a crate::water::Water>,
    /// Placed actors, and the place drawn (their exterior or interior).
    pub actors: Option<(&'a std::cell::RefCell<crate::actors::ActorSet>, nvv_cooked::interiors::Place)>,
    /// Runs a job on a worker (actor models are read there).
    pub spawn: Option<&'a dyn Fn(Box<dyn FnOnce() + Send>)>,
    /// Real seconds since start (water ripples).
    pub seconds: f32,
}

/// Where the world's draw spends the main thread's time (the Vita at 15 fps outdoors,
/// 2026-12-16): microseconds by part since [`take_draw_parts`], and the frames counted.
pub const DRAW_PARTS: [&str; 12] = ["setup", "objects", "terrain", "lod objects", "lod terrain", "horizon", "cutout", "sky", "layers", "actors", "water", "blended"];
static PARTS_US: [std::sync::atomic::AtomicU64; 12] = [const { std::sync::atomic::AtomicU64::new(0) }; 12];
/// The same parts for the last frame alone, with the packed GL calls' share of the whole draw,
/// to name what made one late frame late (the app's `SPIKE` line).
pub const FRAME_DRAW_PARTS: [&str; 13] = ["dw.setup", "dw.objects", "dw.terrain", "dw.lodobj", "dw.lodterr", "dw.horizon", "dw.cutout", "dw.sky", "dw.layers", "dw.actors", "dw.water", "dw.blended", "dw.gl"];
static FRAME_US: [std::sync::atomic::AtomicU64; 13] = [const { std::sync::atomic::AtomicU64::new(0) }; 13];

/// The last frame's world draw by part, microseconds ([`FRAME_DRAW_PARTS`]), reset.
pub fn take_frame_draw() -> [u64; 13] {
    std::array::from_fn(|k| FRAME_US[k].swap(0, std::sync::atomic::Ordering::Relaxed))
}
static PARTS_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PARTS_DRAWS: [std::sync::atomic::AtomicU32; 12] = [const { std::sync::atomic::AtomicU32::new(0) }; 12];
static PARTS_GL: [std::sync::atomic::AtomicU64; 12] = [const { std::sync::atomic::AtomicU64::new(0) }; 12];
static GL_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Microseconds spent finishing the helpers' plans after the near passes, summed until taken.
/// This tail is included in the elapsed time before the end of the far objects pass.
pub static PLAN_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Of each part of the world draw, the average milliseconds a frame in the packed draws' GL
/// calls ([`crate::packed::GL_US`]) since the last call; the rest is the CPU's own walk.
pub fn take_draw_gl() -> Option<[f32; 12]> {
    use std::sync::atomic::Ordering::Relaxed;
    let n = GL_FRAMES.swap(0, Relaxed);
    let us: Vec<u64> = PARTS_GL.iter().map(|a| a.swap(0, Relaxed)).collect();
    (n > 0).then(|| std::array::from_fn(|k| us[k] as f32 / n as f32 / 1000.0))
}

/// The world draw's average milliseconds and draws a frame by part ([`DRAW_PARTS`]) since
/// the last call, None when nothing was drawn.
pub fn take_draw_parts() -> Option<[(f32, f32); 12]> {
    use std::sync::atomic::Ordering::Relaxed;
    let n = PARTS_FRAMES.swap(0, Relaxed);
    let us: Vec<u64> = PARTS_US.iter().map(|a| a.swap(0, Relaxed)).collect();
    let draws: Vec<u32> = PARTS_DRAWS.iter().map(|a| a.swap(0, Relaxed)).collect();
    (n > 0).then(|| std::array::from_fn(|k| (us[k] as f32 / n as f32 / 1000.0, draws[k] as f32 / n as f32)))
}

pub fn draw_world(
    r: &mut Renderer,
    near: &CookedWorld,
    lod: Option<&CookedWorld>,
    viewproj: &Mat4,
    camera: Vec3,
    light: &Lighting,
    clear: [f32; 4],
    small_distance: f32,
    object_far: f32,
    env: &Environment,
) {
    let planes = frustum_planes(viewproj);
    let lamps = r.lamps.clone();
    let own = Some((Vec3::new(light.point[0], light.point[1], light.point[2]), light.point[3])).filter(|p| p.1 >= 1.0);
    let view = View { lamps: &lamps, own, ..View::new(viewproj, &planes, camera, [object_far, MEDIUM_DISTANCE.min(object_far), small_distance], nvv_cooked::LOD_ERRORS, r.lod_pixels) };
    // Not by `Renderer::lod_pixels`: the ground under the loaded cells must be at a whole level.
    let far_view = View::new(viewproj, &planes, camera, [light.fog_far; 3], nvv_cooked::DISTANT_LOD_ERRORS, LOD_PIXELS);
    // Nearest first: an alpha-tested surface hides nothing behind it, but is hidden itself.
    let mut cells: Vec<&Cell> = near.cells.values().filter(|c| c.drawn()).collect();
    let away = |c: &Cell| (Vec3::from(c.matrix.w_axis.truncate()) - camera).truncate().length_squared();
    cells.sort_by(|a, b| away(a).total_cmp(&away(b)));
    let squares: Vec<&Cell> = lod.map_or(Vec::new(), |l| l.cells.values().collect());
    // The loaded near cells (9 to 25), asked whether any lies in a square of cells: as many
    // map lookups as the square has cells, per batch and frame, held the horizon's draw at
    // 21 ms a frame on the Vita (2026-12-16). The same answer.
    // One still fading in has its distant look behind it.
    let loaded: Vec<(i32, i32)> = near.cells.iter().filter(|c| c.1.share >= 1.0).map(|c| *c.0).collect();
    let near_in = |g: (i32, i32), side: i32| loaded.iter().any(|k| k.0 >= g.0 && k.0 < g.0 + side && k.1 >= g.1 && k.1 < g.1 + side);
    // The cell maps alone go to the helpers (the worlds hold their readers' channels).
    let (near_cells, lod_cells) = (&near.cells, lod.map(|l| &l.cells));
    let replaced = |sq: &Cell, id: u8| -> bool {
        if id == nvv_cooked::NO_CELL {
            near_in(sq.grid, 4)
        } else {
            near_cells.get(&(sq.grid.0 + (id >> 2) as i32, sq.grid.1 + (id & 3) as i32)).is_some_and(|c| c.share >= 1.0)
        }
    };
    let horizon_view = View::new(viewproj, &planes, camera, [light.fog_far; 3], nvv_cooked::HORIZON_LOD_ERRORS, LOD_PIXELS);
    let blocks: Vec<&Cell> = lod.and_then(|l| l.horizon.as_ref()).map_or(Vec::new(), |h| h.cells.values().collect());
    // At any distance, and coarser as it grows like the cells they were baked as.
    let imposter_view = View::new(viewproj, &planes, camera, [light.fog_far; 3], nvv_cooked::LOD_ERRORS, LOD_PIXELS);
    let imposters: Vec<&Cell> = near.imposters.iter().flat_map(|i| i.cells()).collect();
    let nearer = |block: &Cell, id: u8| {
        let side = nvv_cooked::LOD_CELLS;
        let g = (block.grid.0 + (id >> 2) as i32 * side, block.grid.1 + (id & 3) as i32 * side);
        // A single streamed cell cannot replace a whole mountain square.
        // Keep the horizon until its corresponding LOD square is resident.
        lod_cells.is_some_and(|c| c.contains_key(&g))
    };
    // What each pass of each cell draws, worked out on all the cores at once (the frame's
    // helpers, `par`), then given to the GPU from this thread in the order it always was: the
    // same draws (2026-12-16, about 7 ms of the Vita's frame was this choosing, on one core).
    let mut tasks: Vec<Task> = Vec::with_capacity(3 * cells.len() + 3 * squares.len() + 2 * blocks.len() + 3 * imposters.len());
    let mut ends = [0usize; 12];
    // The main thread draws the two near opaque passes directly while the
    // helpers plan the remaining passes. Both use the same runs() traversal.
    tasks.extend(squares.iter().map(|&c| Task::NotReplaced(c, Pass::Objects)).filter(Task::has_batches));
    tasks.extend(imposters.iter().map(|&c| Task::All(&imposter_view, c, Pass::Objects)).filter(Task::has_batches));
    ends[3] = tasks.len();
    if !squares.is_empty() {
        tasks.extend(squares.iter().map(|&c| Task::All(&far_view, c, Pass::Terrain)).filter(Task::has_batches));
    }
    ends[4] = tasks.len();
    tasks.extend(blocks.iter().map(|&c| Task::Horizon(c)).filter(Task::has_batches));
    ends[5] = tasks.len();
    tasks.extend(cells.iter().map(|&c| Task::All(&view, c, Pass::Cutout)).filter(Task::has_batches));
    tasks.extend(squares.iter().map(|&c| Task::NotReplaced(c, Pass::Cutout)).filter(Task::has_batches));
    tasks.extend(blocks.iter().map(|&c| Task::NotNearer(c)).filter(Task::has_batches));
    tasks.extend(imposters.iter().map(|&c| Task::All(&imposter_view, c, Pass::Cutout)).filter(Task::has_batches));
    ends[6] = tasks.len();
    ends[7] = tasks.len();
    tasks.extend(cells.iter().map(|&c| Task::All(&view, c, Pass::TerrainLayers)).filter(Task::has_batches));
    ends[8] = tasks.len();
    ends[9] = tasks.len();
    ends[10] = tasks.len();
    tasks.extend(imposters.iter().map(|&c| Task::All(&imposter_view, c, Pass::Blended)).filter(Task::has_batches));
    tasks.extend(cells.iter().rev().map(|&c| Task::All(&view, c, Pass::Blended)).filter(Task::has_batches));
    ends[11] = tasks.len();
    // Each task's runs go into its own part of one list sized here: a run begins at a batch,
    // so a pass has at most as many runs as batches (nothing is allocated on the helpers,
    // `par`).
    let mut starts = Vec::with_capacity(tasks.len() + 1);
    starts.push(0);
    for task in &tasks {
        starts.push(starts.last().copied().unwrap_or(0) + task.cell().passes[task.pass() as usize].len());
    }
    let mut t = std::time::Instant::now();
    let mut drawn = r.stats.draws;
    let mut gl_was = crate::packed::GL_US.load(std::sync::atomic::Ordering::Relaxed);
    let mut mark = |k: usize, draws: u32| {
        let now = std::time::Instant::now();
        PARTS_US[k].fetch_add((now - t).as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        FRAME_US[k].fetch_add((now - t).as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        PARTS_DRAWS[k].fetch_add(draws.saturating_sub(drawn), std::sync::atomic::Ordering::Relaxed);
        let gl_now = crate::packed::GL_US.load(std::sync::atomic::Ordering::Relaxed);
        PARTS_GL[k].fetch_add(gl_now.saturating_sub(gl_was), std::sync::atomic::Ordering::Relaxed);
        FRAME_US[12].fetch_add(gl_now.saturating_sub(gl_was), std::sync::atomic::Ordering::Relaxed);
        (t, drawn, gl_was) = (now, draws, gl_now);
    };
    PARTS_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    GL_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut joined = std::time::Instant::now();
    #[cfg(feature = "plan-trace")]
    let trace = plan_trace::Trace::new();
    let filled = PLAN_BUF.with(|buf| {
        let mut buf = buf.borrow_mut();
        let total = starts.last().copied().unwrap_or(0);
        if buf.len() < total {
            buf.resize(total, Run { batch: 0, level: 0, first: 0, end: 0, reach: 0, lamp: crate::lamps::NONE, fade: 0.0, share: 1.0 });
        }
        let plan = |k: usize, out: &mut [Run]| match tasks[k] {
            Task::All(v, cell, pass) => v.plan(cell, pass, |_| true, out),
            Task::NotReplaced(sq, pass) => far_view.plan(sq, pass, by_cell(|id| !replaced(sq, id)), out),
            Task::Horizon(block) => {
                // None of it in view: none of it drawn, nothing to ask.
                if !horizon_view.may_see(block, Pass::Terrain) {
                    return 0;
                }
                // In one piece where none of its squares gives way to a nearer one.
                let mut gives_way = by_cell(|id| id != nvv_cooked::NO_CELL && nearer(block, id));
                let whole = !block.batches.iter().any(&mut gives_way);
                horizon_view.plan(block, Pass::Terrain, |b| if b.cell == nvv_cooked::NO_CELL { whole } else { !whole && !gives_way(b) }, out)
            }
            Task::NotNearer(block) => horizon_view.plan(block, Pass::Cutout, by_cell(|id| !nearer(block, id)), out),
        };
        #[cfg(feature = "plan-trace")]
        let plan = |k, out: &mut [Run]| trace.measure(k, || plan(k, out));
        crate::par::parts_with(&mut buf[..], &starts, plan, || {
            // GL stays on the context owner. No simulation or camera data
            // crosses a frame boundary. No helper touches the renderer.
            r.begin(viewproj, camera, light, clear);
            mark(0, r.stats.draws);
            for &cell in cells.iter().filter(|_| !crate::without::left_out(12)) {
                view.draw(r, cell, Pass::Objects, |_| true);
            }
            mark(1, r.stats.draws);
            for &cell in cells.iter().filter(|_| !crate::without::left_out(11)) {
                view.draw(r, cell, Pass::Terrain, |_| true);
            }
            mark(2, r.stats.draws);
            joined = std::time::Instant::now();
        })
    });
    // Only the planning tail still on the critical path after the near draws.
    let tail_us = joined.elapsed().as_micros() as u64;
    PLAN_US.fetch_add(tail_us, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "plan-trace")]
    trace.finish(&tasks, joined, tail_us);
    let submit = |r: &mut Renderer, range: std::ops::Range<usize>| {
        if crate::without::left_out(10) && (ends[2]..ends[5]).contains(&range.start) {
            return;
        }
        PLAN_BUF.with(|buf| {
            let buf = buf.borrow();
            for k in range {
                tasks[k].cell().submit(r, &buf[starts[k]..starts[k] + filled[k]]);
            }
        })
    };
    // The scan reads only the current actor state. GPU passes remain ordered
    // even on the serial path or when the actor list is empty.
    let mut static_passes = |r: &mut Renderer, half: crate::actors::Half| {
        if half == crate::actors::Half::Rest {
            mark(9, r.stats.draws);
            submit(r, ends[5]..ends[6]);
            mark(6, r.stats.draws);
            if let Some((sky, frame)) = env.sky {
                sky.draw(r, frame, camera, light.fog_far, env.seconds);
            }
            mark(7, r.stats.draws);
            submit(r, ends[7]..ends[8]);
            r.leave_packed();
            mark(8, r.stats.draws);
            return;
        }
        submit(r, ends[2]..ends[3]);
        mark(3, r.stats.draws);
        if !squares.is_empty() {
            // Rectangle around the loaded cells.
            let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for g in cells.iter().map(|c| c.grid) {
                rect = [rect[0].min(g.0 as f32 * 4096.0), rect[1].min(g.1 as f32 * 4096.0), rect[2].max((g.0 + 1) as f32 * 4096.0), rect[3].max((g.1 + 1) as f32 * 4096.0)];
            }
            if cells.is_empty() {
                rect = [0.0; 4];
            }
            r.set_sink(rect, 2000.0);
            submit(r, ends[3]..ends[4]);
            r.set_sink([0.0; 4], 0.0);
        }
        mark(4, r.stats.draws);
        // The horizon where no square is, nor any near cell while the squares are read.
        submit(r, ends[4]..ends[5]);
        r.leave_packed();
        mark(5, r.stats.draws);
    };
    if let Some((actors, place)) = env.actors {
        let inline = |job: Box<dyn FnOnce() + Send>| job();
        actors.borrow_mut().draw_after(r, place, viewproj, &planes, camera, light, env.seconds, env.spawn.unwrap_or(&inline), static_passes);
    } else {
        static_passes(r, crate::actors::Half::Solid);
        static_passes(r, crate::actors::Half::Rest);
    }
    mark(9, r.stats.draws);
    if let Some(water) = env.water {
        let sky = env.sky.map_or([light.fog_col.x, light.fog_col.y, light.fog_col.z], |(_, f)| crate::sky::Sky::horizon(f));
        water.draw(r, viewproj, &planes, camera, light, &crate::water::WaterLight { sky, seconds: env.seconds });
    }
    mark(10, r.stats.draws);
    // Blends over each other want the farthest first.
    submit(r, ends[10]..ends[11]);
    r.end();
    mark(11, r.stats.draws);
}

/// One pass of one cell to work out for [`draw_world`], and how it is filtered.
enum Task<'a> {
    All(&'a View<'a>, &'a Cell, Pass),
    /// A square's batches not replaced by a loaded near cell (the far view).
    NotReplaced(&'a Cell, Pass),
    /// A horizon block's terrain, its squares giving way to nearer ones.
    Horizon(&'a Cell),
    /// A horizon block's cutouts not under a nearer square or cell.
    NotNearer(&'a Cell),
}

impl Task<'_> {
    fn has_batches(&self) -> bool {
        !self.cell().passes[self.pass() as usize].is_empty()
    }

    fn cell(&self) -> &Cell {
        match *self {
            Task::All(_, c, _) | Task::NotReplaced(c, _) | Task::Horizon(c) | Task::NotNearer(c) => c,
        }
    }

    fn pass(&self) -> Pass {
        match *self {
            Task::All(_, _, p) | Task::NotReplaced(_, p) => p,
            Task::Horizon(_) => Pass::Terrain,
            Task::NotNearer(_) => Pass::Cutout,
        }
    }
}

thread_local! {
    /// [`draw_world`]'s runs, kept between frames (it draws on one thread).
    static PLAN_BUF: std::cell::RefCell<Vec<Run>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn height_in<'a>(cells: impl Iterator<Item = &'a Cell>, x: f32, y: f32) -> Option<f32> {
    let grid = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
    let mut cells = cells;
    let cell = cells.find(|c| c.grid == grid)?;
    height_of(grid, cell.heights.as_ref()?, x, y)
}

/// The land's heights about a place, to be asked on another thread.
#[derive(Clone, Default)]
pub struct Heights(Vec<((i32, i32), std::sync::Arc<Vec<f32>>)>);

impl Heights {
    fn about<'a>(cells: impl Iterator<Item = &'a Cell>, lo: Vec3, hi: Vec3) -> Heights {
        let of = |v: f32| (v / 4096.0).floor() as i32;
        let near = |g: (i32, i32)| (of(lo.x)..=of(hi.x)).contains(&g.0) && (of(lo.y)..=of(hi.y)).contains(&g.1);
        Heights(cells.filter(|c| near(c.grid)).filter_map(|c| Some((c.grid, c.heights.clone()?))).collect())
    }

    /// As [`StreamedWorld::height_at`], of what lies about that place.
    pub fn at(&self, x: f32, y: f32) -> Option<f32> {
        let grid = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
        height_of(grid, &self.0.iter().find(|c| c.0 == grid)?.1, x, y)
    }
}

fn height_of(grid: (i32, i32), h: &[f32], x: f32, y: f32) -> Option<f32> {
    // Bilinear between the four LAND vertices around the point (128 units apart).
    let fx = ((x - grid.0 as f32 * 4096.0) / 128.0).clamp(0.0, 32.0);
    let fy = ((y - grid.1 as f32 * 4096.0) / 128.0).clamp(0.0, 32.0);
    let (c0, r0) = ((fx.floor() as usize).min(31), (fy.floor() as usize).min(31));
    let (u, v) = (fx - c0 as f32, fy - r0 as f32);
    let at = |r: usize, c: usize| h.get(r * 33 + c).copied();
    let (a, b, c, d) = (at(r0, c0)?, at(r0, c0 + 1)?, at(r0 + 1, c0)?, at(r0 + 1, c0 + 1)?);
    Some((a * (1.0 - u) + b * u) * (1.0 - v) + (c * (1.0 - u) + d * u) * v)
}

/// Opaque and alpha-tested objects, terrain bases, terrain layers, then blended objects.
fn draw_cells<'a>(
    cells: impl Iterator<Item = &'a Cell> + Clone,
    r: &mut Renderer,
    viewproj: &Mat4,
    camera: Vec3,
    light: &Lighting,
    clear: [f32; 4],
    small_distance: f32,
) {
    let planes = frustum_planes(viewproj);
    let far = light.fog_far;
    let view = View::new(viewproj, &planes, camera, [far, MEDIUM_DISTANCE.min(far), small_distance], nvv_cooked::LOD_ERRORS, r.lod_pixels);
    r.begin(viewproj, camera, light, clear);
    for pass in [Pass::Objects, Pass::Terrain, Pass::Cutout, Pass::TerrainLayers, Pass::Blended] {
        for cell in cells.clone() {
            view.draw(r, cell, pass, |_| true);
        }
    }
    r.end();
}

/// Where the world is seen from.
#[derive(Clone, Copy)]
struct View<'a> {
    planes: &'a [Vec4; 6],
    /// The planes' normals' lengths, once a frame: the sphere test took them for every batch
    /// of every pass (six square roots each; thousands of batches a frame on the Vita,
    /// 2026-12-16). The same arithmetic as [`sphere_visible`].
    lens: [f32; 6],
    camera: Vec3,
    /// How far large, medium and small objects are drawn.
    reach: [f32; 3],
    /// From how far on each level of a batch stays within [`LOD_PIXELS`].
    levels: [f32; 4],
    /// The lamps that light what is seen ([`Renderer::lamps`]; none far off), and the
    /// frame's own point light (the Pip-Boy's, a blast's: where, how far), which goes first.
    lamps: &'a [crate::lamps::Lamp],
    own: Option<(Vec3, f32)>,
}

/// How far off a level may look, in pixels of the Vita's screen (`Renderer::lod_pixels`):
/// 3% to 5% fewer triangles than at 1, and 3 saves no more. The cook keeps thin shapes whole
/// in every level (`nvv-cook`'s `bake::Shapes`); before it did, rails vanished from here on.
pub const LOD_PIXELS: f32 = 2.5;
/// How far objects of a middle size (150 to 500 units: lamp posts, cars, sheds, trees) are
/// drawn: over all the loaded cells, as they are what a street or a camp looks like from afar.
pub const MEDIUM_DISTANCE: f32 = 9000.0;
/// A batch whose radius is under this share of its depth is not drawn: about a third of a
/// pixel across at 720x408 (the user's port, nvv_render_jobs.h `nvv_sphere_outside`).
const TINY: f32 = 0.003;
/// Half the Vita's screen height, pixels.
const SCREEN_HALF: f32 = 272.0;
/// Indices drawn out of view to join two ranges: 170 vertices or so cost the GPU less than
/// another draw costs the CPU.
const BRIDGE: u32 = 384;

/// Whether a batch is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seen {
    /// At this level.
    At(usize),
    /// Out of the view: not needed, but no harm.
    Beside,
    /// Must not show: too far for its size, or another one stands for it.
    Never,
}

/// The ranges of one look to draw next.
#[derive(Clone, Copy)]
struct Run {
    /// The batch it began with.
    batch: usize,
    level: usize,
    first: u32,
    /// Where what is seen ends, and the batches out of view after it.
    end: u32,
    reach: u32,
    /// The lamp that lights it (`crate::lamps`).
    lamp: u8,
    /// How far it is drawn, when it is near the end of that and fades; else 0.
    fade: f32,
    /// The share of it that shows, of a cell that comes in ([`Cell::share_of`]).
    share: f32,
}

impl<'a> View<'a> {
    fn new(viewproj: &Mat4, planes: &'a [Vec4; 6], camera: Vec3, reach: [f32; 3], errors: [f32; 4], pixels: f32) -> View<'a> {
        // Pixels a unit takes up at distance 1: the projection's vertical scale.
        let up = Vec3::new(viewproj.x_axis.y, viewproj.y_axis.y, viewproj.z_axis.y).length() * SCREEN_HALF;
        let lens = planes.map(|p| p.truncate().length());
        View { planes, lens, camera, reach, levels: errors.map(|e| e * up / pixels), lamps: &[], own: None }
    }

    /// The lamps that reach any of `cell`'s `pass`, and then the one for one of its batches.
    fn lamps_in(&self, cell: &Cell, pass: Pass) -> u32 {
        if self.lamps.is_empty() {
            return 0;
        }
        let (c, r) = cell.bounds[pass as usize];
        crate::lamps::reaching(self.lamps, c, r.max(0.0))
    }

    fn lamp_of(&self, mask: u32, b: &Batch) -> u8 {
        if mask == 0 || self.own.is_some_and(|(at, reach)| at.distance_squared(b.center) < (reach + b.radius).powi(2)) {
            return crate::lamps::NONE;
        }
        crate::lamps::strongest(self.lamps, mask, b.center, b.radius)
    }

    /// How far `b` is drawn when part of it is in the last [`FADE_BAND`](crate::packed) of
    /// that, else 0.
    fn fade_of(&self, b: &Batch) -> f32 {
        if crate::without::left_out(16) {
            return 0.0;
        }
        let reach = match b.tier {
            Tier::Small => self.reach[2],
            Tier::Medium => self.reach[1],
            _ => return 0.0,
        };
        if b.center.distance(self.camera) + b.radius > reach - crate::packed::FADE_BAND { reach } else { 0.0 }
    }

    /// Whether any batch of `cell`'s `pass` may be drawn: false only when the sphere round
    /// them all (made a little larger, against rounding) is out of view or beyond the
    /// farthest reach, so that each of them would be too.
    fn may_see(&self, cell: &Cell, pass: Pass) -> bool {
        self.may_see_round(cell.bounds[pass as usize])
    }

    fn may_see_round(&self, (c, r): (Vec3, f32)) -> bool {
        if r < 0.0 {
            return false;
        }
        let r = r * 1.001 + 1.0;
        let reach = self.reach[0].max(self.reach[1]).max(self.reach[2]);
        c.distance(self.camera) - r < reach && self.visible(c, r)
    }

    /// [`sphere_visible`] with the lengths taken once.
    fn visible(&self, c: Vec3, r: f32) -> bool {
        self.planes.iter().zip(self.lens).all(|(p, len)| p.truncate().dot(c) + p.w >= -r * len)
    }

    fn sees(&self, b: &Batch) -> Seen {
        let reach = match b.tier {
            Tier::Small => self.reach[2],
            Tier::Medium => self.reach[1],
            _ => self.reach[0],
        };
        let away = b.center.distance(self.camera) - b.radius;
        if away >= reach {
            Seen::Never
        } else if !self.visible(b.center, b.radius) || self.tiny(b.center, b.radius) {
            Seen::Beside
        } else {
            use std::sync::atomic::Ordering::Relaxed;
            let l = steady(b.level.load(Relaxed), away, |away| (1..4).rev().find(|&l| away >= self.levels[l]).unwrap_or(0));
            b.level.store(l as u8, Relaxed);
            Seen::At(l)
        }
    }

    /// Too small to see: a radius under [`TINY`] of the depth in front of the camera. From the
    /// user's port (vita/nvv-game/native/nvv_render_jobs.h, `nvv_sphere_outside`: the depth
    /// from the near plane, normalised, against 0.003).
    fn tiny(&self, c: Vec3, r: f32) -> bool {
        let p = self.planes[4];
        let depth = (p.truncate().dot(c) + p.w) / self.lens[4];
        depth > 0.0 && r < depth * TINY
    }

    /// Draws one pass of a cell: its batches in view that are `wanted`, in as few draws as
    /// their places in the pages allow.
    /// [`View::draw`]'s runs, worked out only (no GL) into `out` (as long as the pass has
    /// batches at least), for [`Cell::submit`] later, maybe on another thread. How many.
    fn plan(&self, cell: &Cell, pass: Pass, mut wanted: impl FnMut(&Batch) -> bool, out: &mut [Run]) -> usize {
        if !self.may_see(cell, pass) {
            return 0;
        }
        let mut n = 0;
        let near = |b: &Batch| !(b.look.layer && crate::without::left_out(15) && b.center.distance(self.camera) - b.radius > 4000.0);
        let ground = pass == Pass::Terrain;
        let seen = |b: &Batch| if wanted(b) && near(b) && cell.share_of(b, ground) > 0.0 { self.sees(b) } else { Seen::Never };
        let mask = self.lamps_in(cell, pass);
        runs(&cell.batches, cell.passes[pass as usize].clone(), seen, |b| (self.lamp_of(mask, b), self.fade_of(b), cell.share_of(b, ground)), &mut |run| {
            if let Some(run) = run {
                out[n] = run;
                n += 1;
            }
        });
        if pass == Pass::Cutout {
            // The near ones first: what is behind a leaf need not be worked out (nothing hides a cut-out's
            // pixels from the graphics chip but the depth already there). A forest is many leaves deep.
            // In steps, not each by its distance: beside each other they lie by their picture, and a change of it
            // for each cost the main thread half a millisecond (the Strip, the Vita, 2026-12-28).
            let step = |r: &Run| {
                let b = &cell.batches[r.batch];
                let away = b.center.distance(self.camera) - b.radius;
                if crate::without::left_out(14) {
                    return (away.max(0.0) / 200.0) as u32;
                }
                (away > 700.0) as u32 + (away > 2500.0) as u32
            };
            out[..n].sort_by_key(step);
        }
        n
    }

    fn draw(&self, r: &mut Renderer, cell: &Cell, pass: Pass, wanted: impl Fn(&Batch) -> bool) {
        if !self.may_see(cell, pass) {
            return;
        }
        let mut flush = |run: Option<Run>| {
            if let Some(run) = run {
                let b = &cell.batches[run.batch];
                if let Some(page) = cell.pages.get(b.page as usize) {
                    r.packed.lamp = run.lamp;
                    r.packed.fade = cell.fades(&run);
                    r.draw_packed(page, &b.look, &cell.matrix, run.first, run.end - run.first);
                }
            }
        };
        let ground = pass == Pass::Terrain;
        let seen = |b: &Batch| if wanted(b) && cell.share_of(b, ground) > 0.0 { self.sees(b) } else { Seen::Never };
        let mask = self.lamps_in(cell, pass);
        runs(&cell.batches, cell.passes[pass as usize].clone(), seen, |b| (self.lamp_of(mask, b), self.fade_of(b), cell.share_of(b, ground)), &mut flush);
        (r.packed.lamp, r.packed.fade) = (crate::lamps::NONE, None);
    }
}

impl Cell {
    /// To be drawn in full from now on, or no more: over [`CELL_FADE`], or at once where nobody sees it.
    fn show(&mut self, shown: bool, seen: bool, now: Instant) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if !seen {
            (self.share, self.born) = (shown as u8 as f32, None);
            return;
        }
        // One turned back half way goes on from there.
        let done = if shown { self.share } else { 1.0 - self.share };
        self.born = now.checked_sub(std::time::Duration::from_secs_f32(done * CELL_FADE)).or(Some(now));
    }

    fn fade(&mut self, now: Instant) {
        if let Some(born) = self.born {
            let done = if crate::without::left_out(16) { 1.0 } else { (now.saturating_duration_since(born).as_secs_f32() / CELL_FADE).min(1.0) };
            self.share = if self.shown { done } else { 1.0 - done };
            self.born = self.born.filter(|_| done < 1.0);
        }
    }

    /// Whether any of it is drawn.
    fn drawn(&self) -> bool {
        self.shown || self.share > 0.0
    }

    /// How much of `b` shows while the cell comes in: of its ground all, which stands where the distant one
    /// sinks at once; the layers over that together, or their patches' edges would show; the rest patch by patch.
    fn share_of(&self, b: &Batch, ground: bool) -> f32 {
        match () {
            _ if ground || self.share >= 1.0 => 1.0,
            _ if b.look.layer => self.share,
            _ => patch_share(self.share, b.cell),
        }
    }

    /// How `run` fades: at the end of its reach, and while the cell comes in.
    fn fades(&self, run: &Run) -> Option<(f32, f32)> {
        (run.fade > 0.0 || run.share < 1.0).then_some((if run.fade > 0.0 { run.fade } else { 1e6 }, run.share))
    }

    /// Draws the runs [`View::plan`] chose, as [`View::draw`] draws them.
    fn submit(&self, r: &mut Renderer, runs: &[Run]) {
        for run in runs {
            let b = &self.batches[run.batch];
            if let Some(page) = self.pages.get(b.page as usize) {
                r.packed.lamp = run.lamp;
                r.packed.fade = self.fades(run);
                r.draw_packed(page, &b.look, &self.matrix, run.first, run.end - run.first);
            }
        }
        (r.packed.lamp, r.packed.fade) = (crate::lamps::NONE, None);
    }
}

/// Within one pass a streamed replacement depends only on the batch's cell byte.
/// Keep all 256 keys distinct (including NO_CELL). A new closure per job avoids
/// sharing mutable data between helpers or retaining answers across stream changes.
fn by_cell(mut lookup: impl FnMut(u8) -> bool) -> impl FnMut(&Batch) -> bool {
    let mut answers = [None; 256];
    move |batch| *answers[batch.cell as usize].get_or_insert_with(|| lookup(batch.cell))
}

/// Goes through `range` of a cell's batches and gives each run of indices to draw to `flush`.
fn runs(batches: &[Batch], range: std::ops::Range<usize>, mut seen: impl FnMut(&Batch) -> Seen, look: impl Fn(&Batch) -> (u8, f32, f32), flush: &mut dyn FnMut(Option<Run>)) {
    let mut run: Option<Run> = None;
    for i in range {
        let b = &batches[i];
        let joins = |run: &Run| {
            let a = &batches[run.batch];
            a.page == b.page && a.look == b.look
        };
        match seen(b) {
            Seen::At(level) => {
                let span = b.lods[level];
                let end = span.first + span.count;
                let (lamp, fade, share) = look(b);
                match run.as_mut().filter(|r| joins(r) && span.first == r.reach && r.lamp == lamp && r.fade == fade && r.share == share) {
                    Some(r) => (r.level, r.end, r.reach) = (level, end, end),
                    None => flush(run.replace(Run { batch: i, level, first: span.first, end, reach: end, lamp, fade, share })),
                }
            }
            Seen::Beside => {
                if let Some(r) = run.as_mut().filter(|r| joins(r)) {
                    let span = b.lods[r.level];
                    if span.first == r.reach && span.first + span.count - r.end <= BRIDGE {
                        r.reach = span.first + span.count;
                    }
                }
            }
            Seen::Never => {}
        }
    }
    flush(run);
}

pub fn frustum_planes(m: &Mat4) -> [Vec4; 6] {
    let row = |i: usize| Vec4::new(m.x_axis[i], m.y_axis[i], m.z_axis[i], m.w_axis[i]);
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 + r2, r3 - r2]
}

/// The sphere test as it was, kept to prove [`View::visible`] the same.
#[cfg(test)]
fn sphere_visible(planes: &[Vec4; 6], c: Vec3, r: f32) -> bool {
    planes.iter().all(|p| p.truncate().dot(c) + p.w >= -r * p.truncate().length())
}

#[cfg(test)]
mod streaming_tests {
    use super::*;
    use std::time::Duration;

    /// Batches of 30 indices a level, the first levels side by side, then the second.
    fn row(textures: &[usize]) -> Vec<Batch> {
        let n = textures.len() as u32;
        let look = |t: usize| Look { texture: Some(t), alpha: Alpha::Opaque, two_sided: false, layer: false, unlit: false, emit: 0, lies: 0, falloff: 0, uv_scale: 1.0 };
        let span = |i: u32, l: u32| Span { first: (l * n + i) * 30, count: 30 };
        (0..n)
            .map(|i| Batch { look: look(textures[i as usize]), page: 0, lods: [span(i, 0), span(i, 1), span(i, 1), span(i, 1)], tier: Tier::Large, cell: i as u8, center: Vec3::ZERO, radius: 1.0, level: NO_LEVEL.into() })
            .collect()
    }

    /// A pass passed over whole (its round out of view or reach) has no batch that would
    /// have been drawn: each of them is out of reach or out of view too.
    #[test]
    fn a_pass_passed_over_whole_draws_nothing_its_batches_would() {
        let proj = Mat4::perspective_rh_gl(1.1, 960.0 / 544.0, 10.0, 200_000.0);
        let look = Mat4::look_at_rh(Vec3::new(-71680.0, 300.0, 8400.0), Vec3::new(-70000.0, 1300.0, 8100.0), Vec3::Z);
        let vp = proj * look;
        let planes = frustum_planes(&vp);
        let view = View::new(&vp, &planes, Vec3::new(-71680.0, 300.0, 8400.0), [60000.0, 9000.0, 3000.0], [1.0; 4], 2.5);
        let look_of = Look { texture: None, alpha: Alpha::Opaque, two_sided: false, layer: false, unlit: false, emit: 0, lies: 0, falloff: 0, uv_scale: 1.0 };
        let span = Span { first: 0, count: 3 };
        let (mut over, mut kept) = (0, 0);
        for g in 0..400u32 {
            // Clusters of batches all about the map, near and far, in and out of view.
            let base = Vec3::new(-140000.0 + (g % 20) as f32 * 7300.0, -70000.0 + (g / 20) as f32 * 7100.0, 6000.0 + (g % 7) as f32 * 900.0);
            let batches: Vec<Batch> = (0..12u32)
                .map(|k| {
                    let tier = [Tier::Large, Tier::Medium, Tier::Small][(k % 3) as usize];
                    let off = Vec3::new(((k * 37 + g) % 29) as f32 * 160.0 - 2300.0, ((k * 53 + g) % 31) as f32 * 150.0 - 2300.0, ((k * 11) % 7) as f32 * 120.0);
                    Batch { look: look_of, page: 0, lods: [span; 4], tier, cell: 0, center: base + off, radius: 20.0 + (k % 5) as f32 * 300.0, level: NO_LEVEL.into() }
                })
                .collect();
            if view.may_see_round(enclosing(&batches)) {
                kept += 1;
            } else {
                over += 1;
                for b in &batches {
                    assert!(!matches!(view.sees(b), Seen::At(_)), "a batch at {} radius {} would have been drawn", b.center, b.radius);
                }
            }
        }
        assert!(over > 50 && kept > 20, "clusters on both sides: {over} passed over, {kept} kept");
    }

    /// The view's sphere test with its lengths taken once a frame answers as the old one,
    /// to the bit, for spheres all about the view's edges.
    #[test]
    fn the_views_sphere_test_answers_as_the_old_one() {
        let proj = Mat4::perspective_rh_gl(1.1, 960.0 / 544.0, 10.0, 200_000.0);
        let look = Mat4::look_at_rh(Vec3::new(-71680.0, 300.0, 8400.0), Vec3::new(-70000.0, 1300.0, 8100.0), Vec3::Z);
        let vp = proj * look;
        let planes = frustum_planes(&vp);
        let view = View::new(&vp, &planes, Vec3::ZERO, [1e9; 3], [1.0; 4], 2.5);
        let (mut seen, mut all) = (0, 0);
        for i in 0..40 {
            for j in 0..40 {
                for k in 0..6 {
                    let c = Vec3::new(-75000.0 + i as f32 * 517.3, -4000.0 + j as f32 * 431.7, 7000.0 + k as f32 * 611.1);
                    let r = 3.0 + ((i * 7 + j * 3 + k) % 23) as f32 * 97.0;
                    assert_eq!(view.visible(c, r), sphere_visible(&planes, c, r), "at {c} radius {r}");
                    seen += view.visible(c, r) as usize;
                    all += 1;
                }
            }
        }
        assert!(seen > 100 && seen < all, "the spheres lie on both sides of the edges: {seen} of {all}");
    }

    fn drawn(batches: &[Batch], seen: &[Seen]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        runs(batches, 0..batches.len(), |b| seen[b.cell as usize], |_| (crate::lamps::NONE, 0.0, 1.0), &mut |r| out.extend(r.map(|r| (r.first, r.end))));
        out
    }

    #[test]
    fn streamed_replacement_cache_preserves_runs_across_loads_and_unloads() {
        let mut cell = new_cell(&CookedCell::default());
        cell.batches = row(&(0..4096).map(|k| k / 13).collect::<Vec<_>>());
        let p = Pass::Objects as usize;
        cell.passes[p] = 0..cell.batches.len();
        cell.bounds[p] = (Vec3::ZERO, 10.0);
        for (i, b) in cell.batches.iter_mut().enumerate() {
            // Repeat all byte values, including whole blocks and nonstandard keys.
            b.cell = (i.wrapping_mul(71) ^ (i >> 8)) as u8;
            b.center.x = if i % 7 == 0 { 4.0 } else { 0.0 };
        }
        let planes = frustum_planes(&Mat4::IDENTITY);
        let view = View::new(&Mat4::IDENTITY, &planes, Vec3::ZERO, [100.0; 3], [1.0; 4], 1.0);
        let empty = Run { batch: 0, level: 0, first: 0, end: 0, reach: 0, lamp: crate::lamps::NONE, fade: 0.0, share: 1.0 };
        let key = |r: &Run| (r.batch, r.level, r.first, r.end, r.reach);
        for phase in [0u8, 1, 23, 255, 0] {
            let wanted = |id: u8| id.wrapping_add(phase) % 3 != 0;
            let mut reference = vec![empty; cell.batches.len()];
            let mut cached = reference.clone();
            let n = view.plan(&cell, Pass::Objects, |b| wanted(b.cell), &mut reference);
            let mut lookups = 0;
            let m = view.plan(&cell, Pass::Objects, by_cell(|id| { lookups += 1; wanted(id) }), &mut cached);
            assert_eq!(lookups, 256);
            assert!(n > 0);
            assert!(reference[..n].iter().map(key).eq(cached[..m].iter().map(key)));
        }
    }

    #[test]
    fn empty_pass_filter_keeps_source_order_and_the_first_nonempty_range() {
        let mut a = new_cell(&CookedCell::default());
        let mut b = new_cell(&CookedCell::default());
        a.grid = (-4, 8);
        b.grid = (4, 0);
        a.passes[Pass::Objects as usize] = 0..4;
        b.passes[Pass::Cutout as usize] = 12..13;
        let tasks = [Task::NotReplaced(&a, Pass::Objects), Task::NotReplaced(&b, Pass::Objects),
            Task::Horizon(&a), Task::NotNearer(&b), Task::NotNearer(&a)];
        let actual: Vec<_> = tasks.into_iter().filter(Task::has_batches).map(|t| (t.cell().grid, t.pass())).collect();
        assert_eq!(actual, [((-4, 8), Pass::Objects), ((4, 0), Pass::Cutout)]);
    }

    #[test]
    fn neighbours_of_one_look_go_in_one_draw() {
        use Seen::*;
        let b = row(&[1, 1, 1, 2, 2]);
        assert_eq!(drawn(&b, &[At(0); 5]), [(0, 90), (90, 150)]);
        // Out of view between two seen: bridged; at the ends: left out.
        assert_eq!(drawn(&b, &[At(0), Beside, At(0), Beside, At(0)]), [(0, 90), (120, 150)]);
        assert_eq!(drawn(&b, &[Beside, At(0), Beside, Beside, Beside]), [(30, 60)]);
        // What must not show is never bridged.
        assert_eq!(drawn(&b, &[At(0), Never, At(0), Never, Never]), [(0, 30), (60, 90)]);
        // Levels lie apart.
        assert_eq!(drawn(&b, &[At(0), At(1), At(1), Never, At(3)]), [(0, 30), (180, 240), (270, 300)]);
        assert!(drawn(&b, &[Beside; 5]).is_empty());
    }

    #[test]
    fn what_is_near_the_end_of_its_reach_fades() {
        let vp = Mat4::perspective_rh_gl(60f32.to_radians(), 960.0 / 544.0, 10.0, 30000.0);
        let planes = frustum_planes(&vp);
        let view = View::new(&vp, &planes, Vec3::ZERO, [14000.0, 9000.0, 3500.0], nvv_cooked::LOD_ERRORS, 1.0);
        let mut b = row(&[1]).remove(0);
        (b.tier, b.radius) = (Tier::Small, 20.0);
        for (z, fade) in [(2900.0, 0.0), (3100.0, 3500.0), (3400.0, 3500.0)] {
            b.center = Vec3::new(0.0, 0.0, -z);
            assert_eq!(view.fade_of(&b), fade, "{z}");
        }
        b.tier = Tier::Large;
        assert_eq!(view.fade_of(&b), 0.0);
        // A cell coming in: its objects fade, its ground does not.
        let mut cell = new_cell(&CookedCell::default());
        (cell.passes[Pass::Objects as usize], cell.passes[Pass::Terrain as usize]) = (0..1, 1..2);
        let run = |cell: &Cell, ground, fade| Run { batch: 0, level: 0, first: 0, end: 0, reach: 0, lamp: crate::lamps::NONE, fade, share: cell.share_of(&b, ground) };
        assert_eq!(cell.fades(&run(&cell, false, 0.0)), None);
        assert_eq!(cell.fades(&run(&cell, false, 3500.0)), Some((3500.0, 1.0)));
        cell.share = 0.1;
        assert_eq!(cell.fades(&run(&cell, false, 0.0)), Some((1e6, 0.5)));
        assert_eq!(cell.fades(&run(&cell, true, 0.0)), None);
    }

    #[test]
    fn with_little_room_only_what_lies_behind_goes() {
        let loaded: Vec<(i32, i32)> = (-2..=1).flat_map(|x| (-1..=1).map(move |y| (x, y))).collect();
        // Going east from (0, 0): the column two behind goes, what is about the camera stays.
        let wanted = wanted_squares((0, 0), (1, 0), Vec3::new(6000.0, 2000.0, 0.0), 1, 1);
        assert_eq!(left_behind(loaded.iter(), &wanted), [(-2, -1), (-2, 0), (-2, 1)]);
        let stands = wanted_squares((0, 0), (0, 0), Vec3::new(2000.0, 2000.0, 0.0), 1, 1);
        assert_eq!(left_behind(stands.iter(), &stands), []);
    }

    #[test]
    fn squares_ahead_are_drawn_in_full_while_there_is_room() {
        let cells = |bytes: usize| -> Vec<((i32, i32), usize)> { (-2..=2).flat_map(|x| (-1..=1).map(move |y| ((x, y), bytes))).collect() };
        let order = wanted_squares((0, 0), (1, 0), Vec3::new(6000.0, 2000.0, 0.0), 1, 1);
        // Open land: all that is there.
        assert_eq!(in_full(cells(2), (0, 0), &order, 1, 1, 40).len(), 15);
        // A forest: what lies about the camera, whatever it holds.
        let mut close = in_full(cells(5), (0, 0), &order, 1, 1, 40);
        close.sort();
        assert_eq!(close, (-1..=1).flat_map(|x| (-1..=1).map(move |y| (x, y))).collect::<Vec<_>>());
        // Between the two the ones ahead before the ones behind.
        let some = in_full(cells(3), (0, 0), &order, 1, 1, 38);
        assert!(some.len() == 12 && some.iter().all(|g| g.0 >= -1), "{some:?}");
    }

    #[test]
    fn a_cell_turned_back_half_way_goes_on_from_there() {
        let mut c = Cell { grid: (0, 0), matrix: Mat4::IDENTITY, pages: Vec::new(), batches: Vec::new(), passes: Default::default(), bounds: Default::default(), tex_ids: Vec::new(), gpu_bytes: 0, heights: None, born: None, share: 0.0, shown: false };
        let t = Instant::now() + std::time::Duration::from_secs(60);
        let after = |s: f32| t + std::time::Duration::from_secs_f32(s);
        assert!(!c.drawn());
        c.show(true, true, t);
        c.fade(after(CELL_FADE * 0.25));
        assert!((c.share - 0.25).abs() < 0.01 && c.drawn());
        c.show(false, true, after(CELL_FADE * 0.25));
        c.fade(after(CELL_FADE * 0.35));
        assert!((c.share - 0.15).abs() < 0.01 && c.drawn(), "{}", c.share);
        c.fade(after(CELL_FADE * 2.0));
        assert!(c.share == 0.0 && !c.drawn() && c.born.is_none());
        // Behind a loading picture at once.
        c.show(true, false, t);
        assert!(c.share == 1.0 && c.born.is_none());
    }

    #[test]
    fn a_cell_comes_in_patch_by_patch_few_of_them_at_once() {
        for k in 0..=100 {
            let shares: Vec<f32> = (0..16).map(|c| patch_share(k as f32 / 100.0, c)).collect();
            assert!(shares.iter().filter(|&&s| s > 0.0 && s < 1.0).count() <= 4, "{k}");
            assert!(k > 0 || shares.iter().all(|&s| s == 0.0));
            assert!(k < 100 || shares.iter().all(|&s| s == 1.0));
        }
        // What is in stays in.
        assert!((0..16).all(|c| (0..100).all(|k| patch_share(k as f32 / 100.0, c) <= patch_share((k + 1) as f32 / 100.0, c))));
    }

    #[test]
    fn a_level_is_taken_where_its_error_is_under_the_pixels_allowed() {
        let vp = Mat4::perspective_rh_gl(60f32.to_radians(), 960.0 / 544.0, 10.0, 30000.0);
        let planes = frustum_planes(&vp);
        let view = View::new(&vp, &planes, Vec3::ZERO, [14000.0, 6000.0, 3500.0], nvv_cooked::LOD_ERRORS, 1.0);
        // A batch big enough to be seen from all these depths (not [`View::tiny`]); its
        // nearest point is where the distances below are counted from.
        let mut b = row(&[1]).remove(0);
        b.radius = 100.0;
        let up = SCREEN_HALF / 30f32.to_radians().tan();
        for (z, level) in [(500.0, 0), (2.0 * up - 10.0, 0), (2.0 * up + 10.0, 1), (4.0 * up + 10.0, 2), (8.0 * up + 10.0, 3)] {
            b.center = Vec3::new(0.0, 0.0, -z - 99.0);
            // (Not drawn before: a level drawn is left for a coarser one past a margin alone.)
            b.level = NO_LEVEL.into();
            assert_eq!(view.sees(&b), Seen::At(level), "{z}");
        }
        for (z, level) in [(2.0 * up - 10.0, 0), (2.0 * up + 10.0, 0), (2.4 * up, 1), (2.0 * up + 10.0, 1), (2.0 * up - 10.0, 0)] {
            b.center = Vec3::new(0.0, 0.0, -z - 99.0);
            assert_eq!(view.sees(&b), Seen::At(level), "{z}, one after the other");
        }
        b.center.z = -15000.0;
        assert_eq!(view.sees(&b), Seen::Never);
        b.center.z = 5000.0;
        assert_eq!(view.sees(&b), Seen::Beside);
        b.tier = Tier::Small;
        assert_eq!(view.sees(&b), Seen::Never);
        // Three pixels allowed: the same levels at a third of the distance.
        b.tier = Tier::Large;
        let view = View::new(&vp, &planes, Vec3::ZERO, [14000.0, 6000.0, 3500.0], nvv_cooked::LOD_ERRORS, 3.0);
        for (z, level) in [(2.0 * up / 3.0 - 10.0, 0), (2.0 * up / 3.0 + 10.0, 1), (8.0 * up / 3.0 + 10.0, 3)] {
            b.center = Vec3::new(0.0, 0.0, -z - 99.0);
            b.level = NO_LEVEL.into();
            assert_eq!(view.sees(&b), Seen::At(level), "{z}");
        }
    }

    #[test]
    fn what_is_under_a_third_of_a_pixel_is_not_drawn() {
        // The user's port's rule (nvv_render_jobs.h `nvv_sphere_outside`): a radius under
        // 0.003 of the depth in front of the near plane (10 here).
        let vp = Mat4::perspective_rh_gl(60f32.to_radians(), 960.0 / 544.0, 10.0, 30000.0);
        let planes = frustum_planes(&vp);
        let view = View::new(&vp, &planes, Vec3::ZERO, [14000.0, 6000.0, 3500.0], nvv_cooked::LOD_ERRORS, 1.0);
        let mut b = row(&[1]).remove(0);
        b.radius = 3.0;
        b.center = Vec3::new(0.0, 0.0, -900.0);
        assert!(matches!(view.sees(&b), Seen::At(_)));
        b.center = Vec3::new(0.0, 0.0, -1100.0);
        assert_eq!(view.sees(&b), Seen::Beside);
        // Behind the camera it is out of view as it was.
        b.center = Vec3::new(0.0, 0.0, 1100.0);
        assert_eq!(view.sees(&b), Seen::Beside);
    }

    #[test]
    fn the_distant_ground_is_whole_where_it_is_sunk() {
        // A square that reaches under the loaded cells is never farther than their far corner.
        let up = SCREEN_HALF / (65f32.to_radians() * 0.5).tan();
        assert!(nvv_cooked::DISTANT_LOD_ERRORS[2] * up / LOD_PIXELS > 2.0 * 4096.0);
    }

    fn walk(v: glam::Vec2, start: Vec3) -> (Motion, Vec3) {
        let (mut m, t) = (Motion::default(), Instant::now());
        let mut p = start;
        for i in 0..90 {
            m.step(p, t + Duration::from_millis(33 * i));
            p += (v * 0.033).extend(0.0);
        }
        (m, p)
    }

    #[test]
    fn standing_still_wants_the_ring_nearest_first() {
        let p = Vec3::new(2048.0, 2048.0, 0.0);
        let w = wanted_squares((0, 0), (0, 0), p, 1, 1);
        assert_eq!(w.len(), 9);
        assert_eq!(w[0], (0, 0));
    }

    #[test]
    fn moving_asks_for_the_cells_ahead_after_those_around() {
        let (m, p) = walk(glam::Vec2::new(1500.0, 0.0), Vec3::new(-2000.0, 2048.0, 0.0));
        let going = m.ahead(p, 4096.0);
        let (c, a) = (CookedWorld::grid_of(p), CookedWorld::grid_of(going));
        assert_eq!((c, a), ((0, 0), (1, 0)));
        let w = wanted_squares(c, a, going, 1, 1);
        assert_eq!(w.len(), 12);
        assert!(w[..9].iter().all(|g| ring(*g, c, 1) <= 1));
        assert!(w[9..].iter().all(|g| g.0 == 2));
    }

    #[test]
    fn looking_ahead_loads_no_more_cells_than_before() {
        // Everything once loaded around the walk: what stays is what stayed before, at most.
        let (c, a) = ((0, 0), (1, 0));
        let held = |a| (-3..=3).flat_map(|y| (-3..=3).map(move |x| (x, y))).filter(|&g| kept(g, c, a, 1, 1, 2)).count();
        assert!(held(a) <= held(c));
        // The wanted cells are never freed.
        assert!(wanted_squares(c, a, Vec3::ZERO, 1, 1).into_iter().all(|g| kept(g, c, a, 1, 1, 2)));
    }

    #[test]
    fn a_jump_is_no_movement() {
        let (mut m, t) = (Motion::default(), Instant::now());
        m.step(Vec3::ZERO, t);
        m.step(Vec3::new(50_000.0, 0.0, 0.0), t + Duration::from_millis(33));
        assert_eq!(m.velocity, glam::Vec2::ZERO);
    }

    #[test]
    fn several_loads_at_once_get_every_texture() {
        let dir = std::env::temp_dir().join(format!("nvv_readtex_{}", std::process::id()));
        let tex = dir.join(nvv_cooked::TEXTURE_DIR);
        let name = |i: usize| format!("{:016x}.dds", (i * 7919) as u64);
        for i in 0..40 {
            let p = nvv_cooked::texture_path(&dir, &name(i));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![i as u8; 500 + i]).unwrap();
        }
        nvv_cooked::texpak::write_clean(&dir, true).unwrap();
        assert!(tex.join(nvv_cooked::texpak::INDEX).is_file());
        let before = nvv_cooked::keep::stats();
        std::thread::scope(|s| {
            for k in 0..6 {
                let (dir, name) = (&dir, &name);
                s.spawn(move || {
                    let mut names: Vec<String> = (k..k + 30).map(name).collect();
                    names.push("00000000000000ff.dds".into()); // in no pack
                    for (n, f) in read_textures(dir, names) {
                        let i = (0..40).find(|&i| name(i) == n);
                        assert_eq!(f.get(), Some(&i.map(|i| vec![i as u8; 500 + i])));
                    }
                });
            }
        });
        // 40 files beside each other: far fewer reads than files.
        assert!(nvv_cooked::keep::stats().reads - before.reads <= 24);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn distant_squares_are_counted_from_a_worlds_corner() {
        // The Mojave: multiples of 4. Freeside's files: x -10, -6, -2, 2, 6; y -8, -4, 0.
        assert_eq!(square_of((-1, 5), 4, (0, 0)), (-4, 4));
        assert_eq!(square_of((-1, -1), 4, (2, 0)), (-2, -4));
        assert_eq!(square_of((-7, 0), 4, (2, 0)), (-10, 0));
        assert_eq!(square_of((2, -5), 4, (2, 3)), (2, -5));
        assert_eq!(square_of((-9, 3), 1, (0, 0)), (-9, 3));
    }

    #[test]
    fn cells_read_together_share_a_texture_file() {
        let dir = Path::new("no-such-folder");
        let (a, b) = (in_flight(dir, "x"), in_flight(dir, "x"));
        assert!(Arc::ptr_eq(&a, &b));
        a.bytes.set(Some(vec![1])).unwrap();
        assert_eq!(b.get(), Some(&Some(vec![1])));
        drop((a, b));
        assert!(in_flight(dir, "x").get().is_none());
    }
}
