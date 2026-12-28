//! Cooking: exterior cells baked into `nvv_cooked` files, with their textures cut down to fit
//! the Vita. Runs on the PC over the user's own game files; the output stays on their devices.

/// The programs of this crate, for the cooker that has them all in one.
#[path = "main.rs"]
pub mod cook;
#[path = "bin/nvv-texpak.rs"]
pub mod texpak;

extern crate self as nvv_cook;

pub mod bake;
pub mod blocks;
pub mod cutout;
pub mod dxt;
pub mod fine;
pub mod grass;
pub mod newer;
pub mod over;
pub mod people;
pub mod relief;
mod same;
pub mod shared;
pub mod trees;
pub mod collision;

use bake::{Batches, Ground, Key, Vertex};
use nvv_cooked::emittance::Source;
use nvv_cooked::{AlphaKind, CookedCell, Tier};
use nvv_esm::typed::Placement;
use nvv_esm::{SceneCell, Store};
use nvv_mesh::{Alpha, Model, Part};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use shared::Memo;
use std::sync::Arc;

/// Objects whose bounding radius (scaled) is below this many units are drawn only up close.
pub const SMALL_RADIUS: f32 = 150.0;
/// Objects up to this radius are drawn to a middle distance.
pub const MEDIUM_RADIUS: f32 = 500.0;
/// Batches are grouped per square of this many units inside a cell, so the frustum and the
/// distance limits cull a part of a cell instead of all of it.
pub const CHUNK: f32 = 1024.0;

/// The game's files as the cook sees them (`fnv_vfs::layers`): archives, loose files and mod folders, by the
/// engine's own rules. Shared by the cook's threads: an archive is held only while its bytes are read.
#[derive(Clone)]
pub struct Vfs {
    files: Arc<fnv_vfs::Vfs>,
    /// Every path, lower case, sorted: a listing is a range of it.
    paths: Arc<Vec<String>>,
}

impl Vfs {
    pub fn open(data_dir: &Path, plugins: &[&str]) -> Vfs {
        let files = fnv_vfs::layers::open(data_dir, plugins);
        for (name, why) in files.broken_archives() {
            eprintln!("the archive {name} is damaged, what it holds may be missing: {why}");
        }
        let paths = Arc::new(files.paths(|_| true));
        Vfs { files: Arc::new(files), paths }
    }

    /// The same files, for another thread.
    pub fn reopen(&self) -> Vfs {
        self.clone()
    }

    /// The paths (lower case) starting with `prefix`, sorted, no repeats.
    pub fn list(&self, prefix: &str) -> Vec<String> {
        let prefix = prefix.to_ascii_lowercase();
        let from = self.paths.partition_point(|p| p.as_str() < prefix.as_str());
        self.paths[from..].iter().take_while(|p| p.starts_with(&prefix)).cloned().collect()
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.read(path)?.ok()
    }
}

#[derive(Default, Debug, Clone)]
pub struct CookStats {
    /// Editor marker models left out, with how many references used each.
    pub markers_skipped: std::collections::BTreeMap<String, usize>,
    pub cells: usize,
    pub instances: usize,
    pub models: usize,
    pub models_failed: usize,
    /// SpeedTree references without a usable billboard (no BNAM or no texture).
    pub speedtrees_skipped: usize,
    /// SpeedTree references drawn as crossed billboard quads.
    pub tree_billboards: usize,
    /// Grass plants.
    pub grass: usize,
    /// Jointed clutter drawn in the pose its reference stores (`XRGD`: skeletons).
    pub posed_clutter: usize,
    /// Loose objects left out of the bake (`nvv_cooked::loose`: drawn, taken and held at
    /// run time from `actors/loose.txt`).
    pub loose_left_out: usize,
    pub out_of_range_instances: usize,
    pub batches: usize,
    pub vertices: usize,
    pub triangles: usize,
    /// Triangles of the three levels drawn from farther away.
    pub far_triangles: [usize; 3],
    /// Triangles left out: without an area or repeated; under the landscape.
    pub empty_triangles: usize,
    /// Alpha-tested triangles drawn without the test (solid in their texture), and left out
    /// (clear in it).
    pub solid_triangles: usize,
    /// Shapes with a light of their own, drawn once more for it.
    pub glowing: usize,
    pub clear_triangles: usize,
    pub buried_triangles: usize,
    pub cell_bytes: usize,
    pub textures: usize,
    pub textures_missing: usize,
    pub texture_bytes_in: usize,
    pub texture_bytes_out: usize,
}

pub struct Cooker<'a> {
    pub store: &'a Store,
    pub vfs: Vfs,
    pub schema: Arc<fnv_nif::schema::Schema>,
    pub out: PathBuf,
    pub skip_mips: u32,
    common: Arc<Common>,
    /// Open archives of workers that ended, for the next ones.
    spare: Vec<Vfs>,
    /// References drawn on their own because they move in place (`actors/objects.txt`,
    /// `nvv-actors --objects`): doors that open where they stand, activators scripts
    /// animate. Their look and collision stay out of the cells' bake.
    pub animated: Arc<std::collections::HashSet<u32>>,
    /// Whether a model has shapes only the editor shows ([`Self::stands_wrong`]).
    bare: HashMap<String, bool>,
    /// Baking what stands in for a place seen from far off, and nothing else.
    imposters: bool,
    /// Models asked for glow cards ([`Self::has_cards`]).
    carded: HashMap<String, bool>,
    /// References scripts disable or enable (`actors/script_toggled.txt`): drawn as loose
    /// objects, out of the bake (`Cooker::is_toggled`).
    pub script_toggled: Arc<nvv_cooked::loose::ScriptToggled>,
    pub collision_stats: collision::CollisionStats,
    pub stats: CookStats,
    /// What mods change of the world (nothing in a plain cook).
    changes: Arc<same::Changes>,
}

/// What the cells have in common, worked out once for every worker (`shared`).
#[derive(Default)]
struct Common {
    models: Memo<String, Option<Arc<Model>>>,
    /// TREE base → its billboard as a two-quad model.
    trees: Memo<u32, Option<Arc<Model>>>,
    /// TREE base → its twig cards, for the cells near the player (`trees`).
    bushes: Memo<u32, Option<Arc<Model>>>,
    /// GRAS -> what grows, its picture, texture and alpha threshold (`grass`).
    grasses: Memo<u32, Option<Arc<(grass::Kind, Vec<grass::Card>, String, u8)>>>,
    /// LTEX -> the grass types it names.
    grass_of: Memo<u32, Arc<Vec<u32>>>,
    /// Worldspace -> its default water height.
    world_water: Memo<u32, Option<f32>>,
    /// Source texture path → cooked file name (None when it could not be read).
    textures: Memo<String, Option<(String, u32)>>,
    /// Source texture path -> where it is solid and where clear.
    coverage: Memo<String, Option<Arc<cutout::Coverage>>>,
    /// Cooked texture name → the side it is to be kept at.
    wanted: std::sync::Mutex<HashMap<String, u32>>,
    /// Lines of `nvv_cooked::lists::{GLOWS, CUTOUTS}`.
    glows: std::sync::Mutex<std::collections::BTreeSet<String>>,
    cutouts: std::sync::Mutex<std::collections::BTreeSet<String>>,
    /// What lies on what in the cells baked (`nvv_cooked::lying`): found while a cell is at hand.
    lying: std::sync::Mutex<Vec<String>>,
    /// Per worldspace, its persistent references by the grid cell they stand in.
    persistent: Memo<u32, Arc<HashMap<(i32, i32), Vec<Placement>>>>,
    /// Model path → its static collision triangles (model space).
    collision_models: Memo<String, Option<Arc<collision::ModelTris>>>,
    /// Model path → how its collision counts for loose objects (`nvv_cooked::loose`).
    body_counts: Memo<String, nvv_cooked::loose::Bodies>,
    /// [`Cooker::emittance_sources`].
    emittance: Memo<(), Arc<(Vec<Source>, HashMap<u32, u16>)>>,
    /// Whether that list is the plain game's (the cells name its places).
    emittance_same: Memo<(), bool>,
}

/// Editor marker meshes the game never shows (XMarker, XMarkerHeading, COCMarkerHeading,
/// door and travel markers): files named `marker*.nif` at the top of `meshes\` or anywhere in
/// a `markers\` folder [observed: Doc Mitchell's house drew its arrival marker's box].
pub fn is_marker_model(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    let file = p.rsplit('\\').next().unwrap_or(&p);
    (p.matches('\\').count() == 1 && file.starts_with("marker")) || p.contains(r"\markers\")
}

/// A line of `nvv_cooked::lists::GLOWS`.
struct Glowing {
    name: String,
    colour: [f32; 3],
    alpha: Option<u8>,
    picture: String,
    map: Option<String>,
}

impl Glowing {
    fn parse(line: &str) -> Option<Glowing> {
        let mut w = line.splitn(6, ' ');
        let name = format!("{}.dds", w.next()?);
        let mut number = || w.next()?.parse::<f32>().ok();
        let colour = [number()?, number()?, number()?];
        let alpha = w.next()?.parse().ok();
        let (picture, map) = w.next()?.split_once('|')?;
        Some(Glowing { name, colour, alpha, picture: picture.to_string(), map: (map != "-").then(|| map.to_string()) })
    }
}

/// Writes a file, making its folder first.
fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

/// FNV-1a 64 of a path: the cooked texture's file name.
pub fn hash_name(path: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}.dds")
}

/// A texture as the steps write it, and its longer side: whole, as
/// `nvv_cooked::wanted` has it cut when it is packed, and with the relief of its normal map
/// (`relief`). `bytes` is the file at `path`.
pub fn whole_texture(vfs: &mut Vfs, path: &str, bytes: Vec<u8>) -> Option<(Vec<u8>, u32)> {
    let h = fnv_dds::DdsHeader::parse(&bytes).ok()?;
    let (w, hh) = h.level_dims(0);
    let strength = relief::strength(path);
    let normal = if strength > 0.0 { relief::normal_paths(path).find_map(|n| vfs.read(&n)) } else { None };
    let raised = normal.and_then(|n| relief::with_relief(&bytes, &n, strength));
    Some((raised.unwrap_or(bytes), w.max(hh) as u32))
}

/// Cooks the texture at `path` into `out` ([`whole_texture`]), unless another step of this cook has, or the plain
/// game's cook that mods go over: its cooked name and longer side.
pub fn keep_texture(vfs: &mut Vfs, out: &Path, path: &str, bytes: Vec<u8>) -> Option<(String, u32)> {
    let name = hash_name(path);
    let to = nvv_cooked::texture_path(out, &name);
    let normal = relief::normal_path(path).unwrap_or_default();
    if to.is_file() || over::as_before(&[path, &normal]) && over::has_picture(&name) {
        let (w, h) = fnv_dds::DdsHeader::parse(&bytes).ok()?.level_dims(0);
        return Some((name, w.max(h) as u32));
    }
    let (made, side) = whole_texture(vfs, path, bytes)?;
    over::write_whole(&to, &made).ok()?;
    Some((name, side))
}

/// A DDS without its `skip` largest levels (header sizes and mip count patched).
pub fn strip_mips(bytes: &[u8], skip: u32) -> Option<Vec<u8>> {
    let h = fnv_dds::DdsHeader::parse(bytes).ok()?;
    let format = h.format().ok()?;
    let levels = h.levels();
    let skip = skip.min(levels.saturating_sub(1));
    if skip == 0 || h.is_cubemap() || format.block_bytes().is_none() {
        return Some(bytes.to_vec());
    }
    let mut offset = h.data_offset();
    for l in 0..skip {
        let (w, hh) = h.level_dims(l);
        offset += format.level_size(w, hh);
    }
    let (w, hh) = h.level_dims(skip);
    let mut out = bytes[..h.data_offset()].to_vec();
    out[12..16].copy_from_slice(&hh.to_le_bytes());
    out[16..20].copy_from_slice(&w.to_le_bytes());
    out[20..24].copy_from_slice(&(format.level_size(w, hh) as u32).to_le_bytes());
    out[28..32].copy_from_slice(&(levels - skip).to_le_bytes());
    out.extend_from_slice(bytes.get(offset..)?);
    Some(out)
}

/// Chunk index (0..16) of a cell-local point (origin at the cell centre).
fn chunk_of(local: [f32; 2]) -> u8 {
    let per_side = (4096.0 / CHUNK) as i32;
    let cx = (((local[0] + 2048.0) / CHUNK).floor() as i32).clamp(0, per_side - 1);
    let cy = (((local[1] + 2048.0) / CHUNK).floor() as i32).clamp(0, per_side - 1);
    (cy * per_side + cx) as u8
}

fn alpha_key(a: Option<Alpha>) -> (AlphaKind, u8) {
    match a.unwrap_or(Alpha::Opaque) {
        Alpha::Opaque => (AlphaKind::Opaque, 0),
        Alpha::Test(t) => (AlphaKind::Test, t),
        Alpha::Blend => (AlphaKind::Blend, 0),
        Alpha::Add => (AlphaKind::Add, 0),
        Alpha::Multiply => (AlphaKind::Multiply, 0),
    }
}

fn ltex_diffuse(store: &Store, ltex: u32) -> Option<String> {
    if ltex == 0 {
        return None;
    }
    let rec = store.get(ltex).ok().flatten()?;
    let txst = nvv_esm::typed::ltex_texture_set(&rec, &store.remapper(rec.plugin))?;
    let set = store.get(txst).ok().flatten()?;
    nvv_esm::typed::texture_set_diffuse(&set)
}

impl<'a> Cooker<'a> {
    pub fn new(store: &'a Store, vfs: Vfs, schema: fnv_nif::schema::Schema, out: PathBuf, skip_mips: u32) -> Cooker<'a> {
        Cooker {
            store,
            vfs,
            schema: Arc::new(schema),
            skip_mips,
            common: Default::default(),
            spare: Vec::new(),
            animated: std::fs::read_to_string(out.join(nvv_cooked::actors::ACTOR_DIR).join("objects.txt")).map(|t| nvv_cooked::objects::Objects::refs(&t)).unwrap_or_default().into(),
            carded: HashMap::new(),
            imposters: false,
            bare: HashMap::new(),
            script_toggled: Arc::new(nvv_cooked::loose::ScriptToggled::load(&out)),
            out,
            collision_stats: Default::default(),
            stats: CookStats::default(),
            changes: Arc::new(same::Changes::new(store)),
        }
    }

    /// A cooker for one more thread: the same inputs and shared results, its own archives
    /// and counts (`take_back` adds them up).
    fn worker(&mut self) -> Cooker<'a> {
        Cooker {
            store: self.store,
            vfs: self.spare.pop().unwrap_or_else(|| self.vfs.reopen()),
            schema: self.schema.clone(),
            out: self.out.clone(),
            skip_mips: self.skip_mips,
            common: self.common.clone(),
            spare: Vec::new(),
            animated: self.animated.clone(),
            carded: HashMap::new(),
            imposters: false,
            bare: HashMap::new(),
            script_toggled: self.script_toggled.clone(),
            collision_stats: Default::default(),
            stats: Default::default(),
            changes: self.changes.clone(),
        }
    }

    fn take_back(&mut self, w: Cooker<'a>) {
        self.stats.add(w.stats);
        self.collision_stats.add(&w.collision_stats);
        self.spare.push(w.vfs);
    }

    /// Cooks a texture that repeats every `length` units on a surface, to be kept at the size
    /// that needs (`nvv_cooked::wanted`), and at two levels under its own or 256 at least.
    fn texture(&mut self, path: &str, length: f32) -> Option<String> {
        let (name, full) = self.texture_whole(path)?;
        self.want(&name, nvv_cooked::wanted::side_for(length).max((full >> 2).min(256)) >> self.skip_mips);
        Some(name)
    }

    /// Cooks a texture to be kept without its `skip` largest levels.
    fn texture_skip(&mut self, path: &str, skip: u32) -> Option<String> {
        let (name, full) = self.texture_whole(path)?;
        self.want(&name, full >> skip);
        Some(name)
    }

    fn want(&self, name: &str, side: u32) {
        let mut wanted = self.common.wanted.lock().unwrap_or_else(|e| e.into_inner());
        let w = wanted.entry(name.to_string()).or_default();
        *w = side.max(*w);
    }

    /// Writes the sizes the cooked textures are to be kept at; after the cook.
    pub fn write_wanted(&self) -> std::io::Result<()> {
        use nvv_cooked::lists;
        for (file, lines) in [(lists::GLOWS, &self.common.glows), (lists::CUTOUTS, &self.common.cutouts)] {
            let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
            if !lines.is_empty() {
                lists::add(&self.out, file, &lines.iter().map(|l| format!("{l}\n")).collect::<String>())?;
            }
        }
        nvv_cooked::wanted::add(&self.out, &self.common.wanted.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn star_texture(&mut self, path: &str) -> Option<String> {
        let out = relief::stars(&self.vfs.read(path)?)?;
        let name = hash_name(&format!("{path}|stars"));
        write_file(&nvv_cooked::texture_path(&self.out, &name), &out).ok()?;
        self.want(&name, 512);
        Some(name)
    }

    /// Cooked file name of a texture and its longer side, cooking it the first time: whole,
    /// as steps beside this one may want more of it.
    fn texture_whole(&mut self, path: &str) -> Option<(String, u32)> {
        let common = self.common.clone();
        common.textures.get(path.to_string(), || {
            let name = self.vfs.read(path).and_then(|bytes| {
                self.stats.texture_bytes_in += bytes.len();
                keep_texture(&mut self.vfs, &self.out, path, bytes)
            });
            if name.is_some() {
                self.stats.textures += 1;
            } else {
                self.stats.textures_missing += 1;
            }
            name
        })
    }

    /// The game's emittance sources (`nvv_cooked::emittance`), the same in every cook of the
    /// same plugins: its lights and the regions with weathers, by their number.
    fn emittance_sources(&self) -> Arc<(Vec<Source>, HashMap<u32, u16>)> {
        self.common.emittance.get((), || {
            let mut ids: Vec<u32> = self.store.of_type(b"LIGH").chain(self.store.of_type(b"REGN")).map(|l| l.form_id).collect();
            ids.sort();
            ids.dedup();
            let mut all = (Vec::new(), HashMap::new());
            for id in ids {
                let Ok(Some(r)) = self.store.get(id) else { continue };
                let source = match nvv_esm::typed::light(&r) {
                    Some(l) => Some(Source::Light(l.color.map(|c| c as f32 / 255.0 * l.fade.max(0.0)))),
                    None => Source::region(&nvv_esm::typed::region_weathers(&r, &self.store.remapper(r.plugin))),
                };
                if let (Some(s), true) = (source, all.0.len() < u16::MAX as usize) {
                    all.0.push(s);
                    all.1.insert(id, all.0.len() as u16);
                }
            }
            Arc::new(all)
        })
    }

    /// The number of the region a lamp shines like, 0 for none: its colour goes with the
    /// region's weather, black by day in the InvertedDaylight ones that the street and porch
    /// lamps name [NVForever world.md section 8 "External emittance"]. A lamp that names
    /// another light keeps its own colour: which rule the game has for those is not known.
    fn lamp_region(&self, emittance: u32) -> u16 {
        let i = self.emit_source(emittance);
        let region = i > 0 && matches!(self.emittance_sources().0.get(i as usize - 1), Some(Source::Region(_)));
        if region { i } else { 0 }
    }

    /// The number of the source a reference names, 0 for none.
    fn emit_source(&self, emittance: u32) -> u16 {
        if emittance == 0 { 0 } else { self.emittance_sources().1.get(&emittance).copied().unwrap_or(0) }
    }

    /// The texture of the light `part` gives off by itself (`relief::glow`), to be added to
    /// the surface; None when it gives off none.
    fn glow_texture(&mut self, part: &Part, alpha_ref: Option<u8>, length: f32) -> Option<String> {
        let (diffuse, glow) = (part.texture.as_ref()?, part.glow.as_ref()?);
        if part.alpha.is_some_and(|a| a.blended()) {
            return None;
        }
        let key = format!("{diffuse}|glow|{:?}|{:.3?}|{alpha_ref:?}", glow.map, glow.color);
        let common = self.common.clone();
        let (name, side) = common.textures.get(key.clone(), || {
            let surface = self.vfs.read(diffuse)?;
            // A glow map that is named but missing: none of it glows.
            let map = match &glow.map {
                Some(m) => Some(self.vfs.read(m)?),
                None => None,
            };
            let out = relief::glow(&surface, map.as_deref(), glow.color, alpha_ref)?;
            let h = fnv_dds::DdsHeader::parse(&out).ok()?;
            let name = hash_name(&key);
            over::write_whole(&nvv_cooked::texture_path(&self.out, &name), &out).ok()?;
            let ([r, g, b], aref) = (glow.color, alpha_ref.map_or("-".to_string(), |a| a.to_string()));
            let line = format!("{} {r} {g} {b} {aref} {diffuse}|{}", name.trim_end_matches(".dds"), glow.map.as_deref().unwrap_or("-"));
            common.glows.lock().unwrap_or_else(|e| e.into_inner()).insert(line);
            self.stats.texture_bytes_out += out.len();
            Some((name, h.width.max(h.height)))
        })?;
        self.want(&name, nvv_cooked::wanted::side_for(length).max((side >> 2).min(128)) >> self.skip_mips);
        Some(name)
    }

    /// Reference `p`'s model in the pose the reference stores (`XRGD` "Ragdoll Bones"), as
    /// NVForever draws posed clutter (engine nvf-play `clutter_pose`, dead-on-spawn.md §5.1):
    /// for a placed MSTT, STAT, MISC or CONT whose model has collision bodies, entry k is the
    /// k-th body's node's transform under its parent (position, angles as a reference's;
    /// the file's root stands for the reference), one entry a body, or the first ones of
    /// more (a skeleton part with the whole skeleton's entries); the nodes without a body
    /// follow their parents. None (the file's own pose) when it does not fit. The cave's
    /// skeletons stood in the file's pose, upright with their arms out (2026-11-29).
    fn posed_model(&mut self, p: &Placement, path: &str) -> Option<Arc<Model>> {
        let base = self.store.get(p.base).ok().flatten()?;
        if !matches!(&base.header.sig, b"MSTT" | b"STAT" | b"MISC" | b"CONT") {
            return None;
        }
        // References are not in the store's index: their XRGD was kept as they were read.
        let xrgd = nvv_esm::typed::ragdoll_bones(p.form_id)?;
        // 28 bytes an entry: a byte, three of padding, six floats [documented: xEdit wbRagdoll].
        let f = |c: &[u8], i: usize| f32::from_le_bytes([c[4 + 4 * i], c[5 + 4 * i], c[6 + 4 * i], c[7 + 4 * i]]);
        let bones: Vec<([f32; 3], [f32; 3])> = xrgd.chunks_exact(28).map(|c| ([f(c, 0), f(c, 1), f(c, 2)], [f(c, 3), f(c, 4), f(c, 5)])).collect();
        if bones.is_empty() || !bones.iter().all(|(a, b)| a.iter().chain(b).all(|v| v.is_finite())) {
            return None;
        }
        let bytes = self.vfs.read(path)?;
        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)).ok()?;
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
        let bodies: Vec<Option<String>> = fnv_collide::nif::extract_collision(&file, &dec).objects.iter().map(|o| o.node_name.clone()).collect();
        if std::env::var("NVV_DEBUG_POSED").is_ok() && path.to_ascii_lowercase().contains("skeleton") {
            eprintln!("posing {:08X} {path}: {} entries, {} bodies", p.form_id, bones.len(), bodies.len());
        }
        // NVForever's `xrgd::matching`.
        let n = match (bones.len(), bodies.len()) {
            (_, 0) => return None,
            (e, b) if e == b => e,
            (e, b) if e > b && b >= 2 => b,
            _ => return None,
        };
        let names = nvv_mesh::node_names(&bytes, &self.schema).ok()?;
        let debug = std::env::var("NVV_DEBUG_POSED").is_ok();
        if debug {
            eprintln!("posed {:08X} {path}: {} entries, {} bodies {:?}", p.form_id, bones.len(), bodies.len(), bodies);
        }
        let mut pose = HashMap::new();
        for (body, (pos, ang)) in bodies.iter().zip(&bones[..n]) {
            let name = body.as_ref()?.to_ascii_lowercase();
            if !names.contains(&name) {
                if debug {
                    eprintln!("  refused: body node {name:?} not among the nodes {names:?}");
                }
                return None;
            }
            let r = ref_rotation(*ang);
            pose.insert(name, (*pos, [r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2]]));
        }
        nvv_mesh::extract_posed(&bytes, &self.schema, &pose).ok().map(Arc::new)
    }

    /// The texture swaps of a base form's model.
    pub fn swaps_of(&self, base: u32) -> Vec<nvv_mesh::swaps::Swap> {
        let Some(r) = self.store.get(base).ok().flatten() else { return Vec::new() };
        nvv_esm::typed::texture_swaps(&r, &self.store.remapper(r.plugin))
            .into_iter()
            .filter_map(|(index, set)| {
                let set = self.store.get(set).ok().flatten().filter(|s| &s.header.sig == b"TXST")?;
                let file = |sub| nvv_esm::typed::texture_set_file(&set, sub);
                Some(nvv_mesh::swaps::Swap::new(index, file(b"TX00").as_deref(), file(b"TX03").as_deref()))
            })
            .collect()
    }

    /// The texture sets those swaps name.
    fn swap_sets(&self, base: u32) -> Vec<u32> {
        let r = self.store.get(base).ok().flatten();
        r.map(|r| nvv_esm::typed::texture_swaps(&r, &self.store.remapper(r.plugin)).into_iter().map(|s| s.1).collect()).unwrap_or_default()
    }

    /// [`Self::model`] of a base form, with its record's texture swaps.
    fn model_of(&mut self, base: u32, path: &str) -> Option<Arc<Model>> {
        let swaps = self.swaps_of(base);
        if swaps.is_empty() {
            return self.model(path);
        }
        let common = self.common.clone();
        common.models.get(format!("{path}{}", nvv_mesh::swaps::key(&swaps)), || {
            self.vfs.read(path).and_then(|b| nvv_mesh::extract_scenery(&b, &self.schema, &swaps).ok()).map(Arc::new)
        })
    }

    fn model(&mut self, path: &str) -> Option<Arc<Model>> {
        let common = self.common.clone();
        common.models.get(path.to_string(), || {
            let m = self.vfs.read(path).and_then(|b| nvv_mesh::extract_scenery(&b, &self.schema, &[]).ok()).map(Arc::new);
            match &m {
                Some(_) => self.stats.models += 1,
                None => self.stats.models_failed += 1,
            }
            m
        })
    }

    /// A SpeedTree as its billboard on two crossed upright quads, BNAM wide and high (× the
    /// reference's scale through its transform), foot at the origin, alpha-tested at 128.
    /// The game has no tree meshes in its archives; its billboards are side views of the trees
    /// (spec-notes/speedtree.md §6).
    fn tree_model(&mut self, base: u32, spt_path: &str) -> Option<Arc<Model>> {
        let common = self.common.clone();
        common.trees.get(base, || self.make_tree(base, spt_path))
    }

    /// A SpeedTree near the player: twig cards about its crown (`trees`), else as far away.
    fn bush_model(&mut self, base: u32, spt_path: &str) -> Option<Arc<Model>> {
        let common = self.common.clone();
        common.bushes.get(base, || self.make_bush(base, spt_path)).or_else(|| self.tree_model(base, spt_path))
    }

    fn make_bush(&mut self, base: u32, spt_path: &str) -> Option<Arc<Model>> {
        let rec = self.store.get(base).ok().flatten()?;
        let (w, h) = nvv_esm::typed::tree_billboard_size(&rec)?;
        let icon = rec.find(b"ICON")?;
        let icon: String = icon.iter().take_while(|&&b| b != 0).map(|&b| (b as char).to_ascii_lowercase()).collect();
        let texture = format!("textures\\trees\\leaves\\{}", icon.trim().replace('/', "\\").trim_start_matches('\\'));
        // CNAM: curvature, two angles, branch dimming, leaf dimming.
        let dimming = rec.find(b"CNAM").and_then(|d| d.get(16..20).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))).unwrap_or(1.0);
        let file = spt_path.rsplit('\\').next()?;
        let bytes = self.vfs.read(spt_path).or_else(|| self.vfs.read(&format!("trees\\{file}")))?;
        let tree = fnv_spt::Tree::parse(&bytes).map_err(|e| eprintln!("{spt_path}: {e}")).ok()?;
        let part = trees::cards(&fnv_spt::generate(&tree), &tree.leaf_uvs, w.max(h), dimming, &texture)?;
        let bound = |f: fn(f32, f32) -> f32, from: f32| std::array::from_fn(|i| part.positions.iter().map(|p| p[i]).fold(from, f));
        let (min, max) = (bound(f32::min, f32::MAX), bound(f32::max, f32::MIN));
        Some(Arc::new(Model { parts: vec![part], min, max }))
    }

    fn make_tree(&self, base: u32, spt_path: &str) -> Option<Arc<Model>> {
        let size = self.store.get(base).ok().flatten().and_then(|r| nvv_esm::typed::tree_billboard_size(&r));
        let texture = nvv_esm::typed::tree_billboard_texture(spt_path);
        match (size, texture) {
            (Some((w, h)), Some(tex)) if w > 0.0 && h > 0.0 => {
                let hw = w * 0.5;
                let mut part = Part { texture: Some(tex), alpha: Some(Alpha::Test(128)), two_sided: true, ..Default::default() };
                for (a, b) in [([-hw, 0.0], [hw, 0.0]), ([0.0, -hw], [0.0, hw])] {
                    let base_i = part.positions.len() as u32;
                    for (xy, z, uv) in [(a, 0.0, [0.0, 1.0]), (b, 0.0, [1.0, 1.0]), (b, h, [1.0, 0.0]), (a, h, [0.0, 0.0])] {
                        part.positions.push([xy[0], xy[1], z]);
                        part.normals.push([0.0, 0.0, 1.0]); // lit like the ground under it
                        part.uvs.push(uv);
                        part.colors.push([255; 4]);
                    }
                    part.indices.extend_from_slice(&[base_i, base_i + 1, base_i + 2, base_i, base_i + 2, base_i + 3]);
                }
                Some(Arc::new(Model { parts: vec![part], min: [-hw, -hw, 0.0], max: [hw, hw, h] }))
            }
            _ => None,
        }
    }

    /// Bakes one decoded cell and writes `cells/<world>_<x>_<y>.nvc`.
    pub fn cook_cell(&mut self, world: u32, cell: &SceneCell) -> std::io::Result<()> {
        let grid = cell.grid.unwrap_or((0, 0));
        let heights = cell.land.as_ref().and_then(|l| l.heights.as_ref());
        let base_z = heights.map_or(0.0, |h| h.iter().copied().fold(f32::MAX, f32::min));
        let origin = [grid.0 as f32 * 4096.0 + 2048.0, grid.1 as f32 * 4096.0 + 2048.0, base_z];
        // The worldspace's persistent references standing in this cell (doors among them) live
        // in its persistent cell, not in the grid cell's own groups.
        let mut placements = cell.placements.clone();
        placements.extend(self.persistent_at(world, grid)?);
        let to = nvv_cooked::cell_path(&self.out, nvv_cooked::EXTERIOR_DIR, world, grid);
        if let Some(c) = self.store.cell(cell.cell) {
            if self.unchanged(&to, c, Some(grid), &placements) {
                return Ok(());
            }
        }
        let water = (cell.info.flags & 2 != 0).then(|| {
            let common = self.common.clone();
            let default = || common.world_water.get(world, || self.store.get(world).ok().flatten().and_then(|w| nvv_esm::sky::world_water(&w, &self.store.remapper(w.plugin)).0));
            // XCLW 3.4e38: no height of its own (as `cook_water`).
            cell.info.water_height.filter(|h| *h < 1e30).or_else(default)
        });
        let cooked = self.bake(world, grid, origin, cell.land.as_ref(), &placements, cell.info.hidden_land, water.flatten());
        self.note_lying(&to, &cooked, false);
        let bytes = cooked.to_packed()?;
        self.stats.cell_bytes += bytes.len();
        write_file(&to, &bytes)
    }

    fn note_lying(&self, to: &Path, cell: &CookedCell, room: bool) {
        if let Some(l) = nvv_cooked::lying::line(to, cell, room) {
            self.common.lying.lock().unwrap_or_else(|e| e.into_inner()).push(l);
        }
    }

    /// After every cell of a new cook was baked: what lies on what in them, so that the packing need not read them all
    /// again for it.
    pub fn write_lying(&self) -> std::io::Result<()> {
        nvv_cooked::lying::keep(&self.out, std::mem::take(&mut *self.common.lying.lock().unwrap_or_else(|e| e.into_inner())))
    }

    /// The strips over the hard edges between grounds in every worldspace of the cook
    /// (`nvv_cooked::seams`): how many cells have some, and the file's length.
    pub fn cook_seams(&mut self, world: u32) -> std::io::Result<(usize, usize)> {
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&self.out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let mut cells = Vec::new();
        for w in worlds {
            cells.extend(self.world_cells(w)?.into_iter().map(|g| (w, g)));
        }
        let made = self.fan_out(&cells, |c, &(w, g)| c.seam_cell(w, g))?;
        let made: Vec<_> = cells.iter().zip(made).filter_map(|(&(w, g), b)| Some(((w, g.0, g.1), b?))).collect();
        let n = made.len();
        let b = nvv_cooked::seams::pack(made);
        write_file(&self.out.join(nvv_cooked::seams::FILE), &b)?;
        Ok((n, b.len()))
    }

    fn seam_cell(&mut self, world: u32, grid: (i32, i32)) -> std::io::Result<Option<Vec<u8>>> {
        let store = self.store;
        let land_of = |x: i32, y: i32| store.exterior_cell(world, x, y).and_then(|c| store.load_scene_cell(c).ok()).and_then(|s| s.land);
        let Some(land) = land_of(grid.0, grid.1) else { return Ok(None) };
        let Some(heights) = land.heights.as_ref() else { return Ok(None) };
        // About the cell's own origin (`cook_cell`).
        let origin = [grid.0 as f32 * 4096.0 + 2048.0, grid.1 as f32 * 4096.0 + 2048.0, heights.iter().copied().fold(f32::MAX, f32::min)];
        let parts = nvv_mesh::terrain::seam_parts(&land, grid, &|dx, dy| land_of(grid.0 + dx, grid.1 + dy).map(std::rc::Rc::new), &|l| ltex_diffuse(store, l));
        if parts.is_empty() {
            return Ok(None);
        }
        let mut cell = CookedCell { world, grid, origin, ..Default::default() };
        let mut batches = Batches::default();
        for (layer, part) in parts {
            let Some(name) = part.texture.as_ref().and_then(|t| self.texture(t, LAND_REPEAT)) else { continue };
            let tex = cell.textures.iter().position(|t| *t == name).unwrap_or_else(|| {
                cell.textures.push(name);
                cell.textures.len() - 1
            }) as u16;
            let (alpha, aref) = alpha_key(part.alpha);
            let c = part.positions[part.positions.len() / 2];
            let key = Key::new(chunk_of([c[0] - origin[0], c[1] - origin[1]]), tex, alpha, aref, Tier::TerrainLayer).layer(layer);
            batches.add(key, part.positions.len(), |i| (std::array::from_fn(|k| part.positions[i][k] - origin[k]), part.normals[i], part.uvs[i], part.colors[i]), &part.indices, None);
        }
        self.finish_batches(batches, &mut cell);
        cell.to_packed().map(Some)
    }

    /// The persistent references of `world` standing in grid cell `grid`.
    pub fn persistent_at(&mut self, world: u32, grid: (i32, i32)) -> std::io::Result<Vec<Placement>> {
        let store = self.store;
        let mut failed = None;
        let by_grid = self.common.persistent.get(world, || {
            let mut by_grid: HashMap<(i32, i32), Vec<Placement>> = HashMap::new();
            for c in store.persistent_cells(world) {
                match store.load_scene_cell(c) {
                    Ok(scene) => {
                        for p in scene.placements {
                            let g = ((p.pos[0] / 4096.0).floor() as i32, (p.pos[1] / 4096.0).floor() as i32);
                            by_grid.entry(g).or_default().push(p);
                        }
                    }
                    Err(e) => failed = Some(e),
                }
            }
            Arc::new(by_grid)
        });
        // Whoever met the error stops the cook, so the short list is never used for long.
        match failed {
            Some(e) => Err(e),
            None => Ok(by_grid.get(&grid).cloned().unwrap_or_default()),
        }
    }

    /// Bakes landscape and placed objects around `origin` into a cooked cell.
    fn bake(&mut self, world: u32, grid: (i32, i32), origin: [f32; 3], land: Option<&nvv_esm::typed::Land>, placements: &[Placement], hidden_land: u32, water: Option<f32>) -> CookedCell {
        self.bake_lit(world, grid, origin, land, placements, None, hidden_land, water)
    }

    /// [`Self::bake`], with `light` multiplied into the vertex colours when given.
    fn bake_lit(
        &mut self,
        world: u32,
        grid: (i32, i32),
        origin: [f32; 3],
        land: Option<&nvv_esm::typed::Land>,
        placements: &[Placement],
        light: Option<&LightBake>,
        hidden_land: u32,
        water: Option<f32>,
    ) -> CookedCell {
        let heights = land.and_then(|l| l.heights.as_ref());
        let mut texture_names: Vec<String> = Vec::new();
        let mut texture_index: HashMap<String, u16> = HashMap::new();
        let mut batches = Batches::default();
        let local = |p: [f32; 3]| [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];

        // A cooked texture's index in this cell's table.
        let mut tex_slot = |name: Option<String>| -> u16 {
            let Some(name) = name else { return nvv_cooked::NO_TEXTURE };
            *texture_index.entry(name.clone()).or_insert_with(|| {
                texture_names.push(name);
                (texture_names.len() - 1) as u16
            })
        };

        // Terrain.
        if let Some(land) = land {
            let store = self.store;
            for (layer, part) in nvv_mesh::terrain::cell_parts(land, grid, &|l| ltex_diffuse(store, l)) {
                let tex = tex_slot(part.texture.as_ref().and_then(|t| self.texture(t, LAND_REPEAT)));
                let (alpha, aref) = alpha_key(part.alpha);
                let tier = if alpha == AlphaKind::Blend { Tier::TerrainLayer } else { Tier::TerrainBase };
                // A terrain part is one quadrant: its centre picks the chunk.
                let c = part.positions[part.positions.len() / 2];
                let chunk = chunk_of([c[0] - origin[0], c[1] - origin[1]]);
                let key = Key::new(chunk, tex, alpha, aref, tier).layer(layer);
                batches.add(key, part.positions.len(), |i| (local(part.positions[i]), part.normals[i], part.uvs[i], part.colors[i]), &part.indices, None);
            }
        }

        // Grass: near objects of one texture, a batch to a chunk.
        if let Some(land) = land {
            let corner = [grid.0 as f32 * 4096.0, grid.1 as f32 * 4096.0, 0.0];
            for (chunk, texture, threshold, part) in self.grow(land, grid, hidden_land, water) {
                let tex = tex_slot(self.texture(&texture, repeat_length(&part)));
                let key = Key::new(chunk, tex, AlphaKind::Test, threshold, Tier::Small).two_sided(true);
                self.stats.grass += part.positions.len() / 8;
                batches.add(key, part.positions.len(), |i| (local(std::array::from_fn(|k| part.positions[i][k] + corner[k])), part.normals[i], part.uvs[i], part.colors[i]), &part.indices, None);
            }
        }

        // What lies under the landscape is never seen, unless the cell hides part of it.
        let ground = heights.filter(|_| hidden_land == 0).and_then(|h| Ground::new(h, origin[2]));

        // Objects.
        for p in placements {
            // Shown and hidden by the game: drawn as a loose object (`nvv-actors --loose`);
            // moving in place: drawn as an animated object (`nvv-actors --objects`).
            // Standing in for a place seen from far off: in a file of its own (`cook_imposters`).
            if p.initially_disabled() || p.primitive || self.is_toggled(p) || self.animated.contains(&p.form_id) || p.imposter != self.imposters {
                continue;
            }
            let Some(path) = self.store.model_of(p.base).ok().flatten() else { continue };
            // Placed water is drawn as water (`water/placed.txt`), not as its bare white square.
            if path.contains("water_placeable") && self.is_pool(p.base) {
                continue;
            }
            if is_marker_model(&path) {
                *self.stats.markers_skipped.entry(path).or_default() += 1;
                continue;
            }
            // A loose object is drawn on its own at run time (it can be taken or moved).
            if !path.ends_with(".spt") && self.is_loose(p, &path) {
                self.stats.loose_left_out += 1;
                continue;
            }
            let model = if path.ends_with(".spt") {
                match self.bush_model(p.base, &path) {
                    Some(m) => {
                        self.stats.tree_billboards += 1;
                        m
                    }
                    None => {
                        self.stats.speedtrees_skipped += 1;
                        continue;
                    }
                }
            } else if let Some(m) = self.posed_model(p, &path) {
                self.stats.posed_clutter += 1;
                m
            } else {
                let Some(model) = self.model_of(p.base, &path) else { continue };
                model
            };
            if model.parts.is_empty() {
                continue;
            }
            let radius = {
                let d = [model.max[0] - model.min[0], model.max[1] - model.min[1], model.max[2] - model.min[2]];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * 0.5 * p.scale.abs()
            };
            let tier = if radius < SMALL_RADIUS {
                Tier::Small
            } else if radius < MEDIUM_RADIUS {
                Tier::Medium
            } else {
                Tier::Large
            };
            let chunk = chunk_of([p.pos[0] - origin[0], p.pos[1] - origin[1]]);
            if !self.instance_fits(&model, p, origin) {
                self.stats.out_of_range_instances += 1;
                continue;
            }
            self.stats.instances += 1;
            for part in &model.parts {
                let tex = tex_slot(part.texture.as_ref().and_then(|t| self.texture(t, repeat_length(part) * p.scale.abs())));
                let (alpha, aref) = alpha_key(part.alpha);
                let aref = part.falloff.and_then(nvv_cooked::falloff::mark).unwrap_or(aref);
                let xf = Xform::of(p);
                let vertex = |i: usize| {
                    let v = vertex_of(part, i, &xf, origin);
                    match light {
                        Some(l) if !part.unlit => (v.0, v.1, v.2, l.lit([v.0[0] + origin[0], v.0[1] + origin[1], v.0[2] + origin[2]], v.1, v.3)),
                        _ => v,
                    }
                };
                let emit = if part.external_emittance { self.emit_source(p.emittance) } else { 0 };
                let key = Key::new(chunk, tex, alpha, aref, tier).two_sided(part.two_sided).unlit(part.unlit).emit(if part.unlit { emit } else { 0 });
                if let Some(name) = self.glow_texture(part, (alpha == AlphaKind::Test).then_some(aref), repeat_length(part) * p.scale.abs()) {
                    let tex = tex_slot(Some(name));
                    batches.add(Key::new(chunk, tex, AlphaKind::Add, 0, tier).two_sided(part.two_sided).unlit(true).emit(emit), part.positions.len(), |i| vertex_of(part, i, &xf, origin), &part.indices, ground.as_ref());
                    self.stats.glowing += 1;
                }
                if alpha == AlphaKind::Test {
                    let split = self.split_cutout(part, aref);
                    self.stats.solid_triangles += split.0.len() / 3;
                    self.stats.clear_triangles += (part.indices.len() - split.0.len() - split.1.len()) / 3;
                    if !split.0.is_empty() {
                        batches.add(key.solid(), part.positions.len(), vertex, &split.0, ground.as_ref());
                    }
                    if !split.1.is_empty() {
                        batches.add(key, part.positions.len(), vertex, &split.1, ground.as_ref());
                    }
                } else {
                    batches.add(key, part.positions.len(), vertex, &part.indices, ground.as_ref());
                }
            }
        }

        self.stats.cells += 1;
        let mut cell = CookedCell { world, grid, origin, textures: texture_names, heights: heights.map(|h| h.to_vec()), ..Default::default() };
        self.finish_batches(batches, &mut cell);
        cell
    }

    /// The grass of a cell (`grass`): per chunk and texture its cards, from the cell's
    /// south-west corner.
    fn grow(&mut self, land: &nvv_esm::typed::Land, grid: (i32, i32), hidden: u32, water: Option<f32>) -> Vec<(u8, String, u8, Part)> {
        let mut textures: Vec<u32> = land.base.iter().copied().chain(land.layers.iter().map(|l| l.texture)).filter(|&t| t != 0).collect();
        textures.sort_unstable();
        textures.dedup();
        let (common, store) = (self.common.clone(), self.store);
        let mut kinds: Vec<Arc<(grass::Kind, Vec<grass::Card>, String, u8)>> = Vec::new();
        let mut grows = Vec::new();
        for t in textures {
            let names = common.grass_of.get(t, || {
                let mut own = Vec::new();
                if let Some(r) = store.get(t).ok().flatten() {
                    let remap = store.remapper(r.plugin);
                    let _ = r.visit(|s, d| {
                        if s == b"GNAM" && d.len() >= 4 {
                            own.push(remap(u32::from_le_bytes([d[0], d[1], d[2], d[3]])));
                        }
                    });
                }
                Arc::new(own)
            });
            let mut own = Vec::new();
            for &g in names.iter().take(grass::TYPES) {
                let Some(k) = common.grasses.get(g, || self.make_grass(g)) else { continue };
                own.push(kinds.iter().position(|o| o.0.form == g).unwrap_or(kinds.len()));
                if *own.last().unwrap_or(&0) == kinds.len() {
                    kinds.push(k);
                }
            }
            if !own.is_empty() {
                grows.push((t, own));
            }
        }
        if grows.is_empty() {
            return Vec::new();
        }
        let plain: Vec<grass::Kind> = kinds.iter().map(|k| k.0.clone()).collect();
        let mut parts: std::collections::BTreeMap<(u8, String, u8), Part> = Default::default();
        for p in grass::place(land, grid, hidden, water, &plain, &grows) {
            let k = &kinds[p.kind];
            let chunk = chunk_of([p.at[0] - 2048.0, p.at[1] - 2048.0]);
            grass::draw(parts.entry((chunk, k.2.clone(), k.3)).or_default(), &p, &k.1, k.0.fit);
        }
        parts.into_iter().map(|((c, t, a), p)| (c, t, a, p)).collect()
    }

    fn make_grass(&mut self, form: u32) -> Option<Arc<(grass::Kind, Vec<grass::Card>, String, u8)>> {
        let kind = grass::Kind::of(&*self.store.get(form).ok().flatten()?, form)?;
        let bytes = self.vfs.read(&kind.model)?;
        let model = nvv_mesh::extract(&bytes, &self.schema).ok()?;
        let part = model.parts.iter().max_by_key(|p| p.indices.len())?;
        let texture = part.texture.clone()?;
        let threshold = match part.alpha { Some(Alpha::Test(t)) => t, _ => 100 };
        let mut cards = grass::cards(part);
        self.shaped_by(&texture);
        let sheet = self.vfs.read(&texture);
        if let Some(sheet) = &sheet {
            cards.iter_mut().for_each(|c| c.trim(|rect, side| cutout::foreign_top(sheet, rect, side, threshold)));
        }
        let threshold = cards.iter().filter_map(|c| {
            sheet.as_ref().map(|s| cutout::kept_ref(s, c.rect(), threshold))
        }).min().unwrap_or(threshold);
        (!cards.is_empty()).then(|| Arc::new((kind, cards, texture, threshold)))
    }

    /// Notes that the picture at `path` has a say in the geometry.
    fn shaped_by(&self, path: &str) {
        let line = format!("{} 1", hash_name(path).trim_end_matches(".dds"));
        self.common.cutouts.lock().unwrap_or_else(|e| e.into_inner()).insert(line);
    }

    /// Cooking mods: makes the pictures of the plain game's cook that they change, and the glows made from them,
    /// again: what shows them stays as it is. How many of each.
    pub fn cook_pictures(&mut self) -> std::io::Result<(usize, usize)> {
        use nvv_cooked::lists;
        let Some(o) = over::over() else { return Ok((0, 0)) };
        let read = |f: &str| nvv_cooked::files::read_to_string(o.base.join(f)).unwrap_or_default();
        let paths: Vec<String> = o.pictures().into_iter().filter(|p| over::has_picture(&hash_name(p))).collect();
        let shone: std::collections::HashSet<String> = read(lists::SHINE).lines().filter_map(|l| l.split(' ').next().map(str::to_string)).collect();
        let shines = self.fan_out(&paths, |c, path| {
            let Some(bytes) = c.vfs.read(path) else { return Ok(None) };
            let Some((name, side)) = keep_texture(&mut c.vfs, &c.out, path, bytes) else { return Ok(None) };
            // (As `texture`: a larger picture than the game's shows some of what it has more.)
            c.want(&name, (side >> 2).min(256));
            let stem = name.trim_end_matches(".dds");
            if !shone.contains(stem) {
                return Ok(Some(String::new()));
            }
            let map = |c: &mut Self, p: Option<String>| p.and_then(|p| c.vfs.read(&p));
            let (normal, mask) = (map(c, relief::normal_path(path)), map(c, relief::mask_path(path)));
            let s = relief::shine(normal.as_deref(), mask.as_deref()).unwrap_or_default();
            Ok(Some(format!("{stem} {:.3} {:.3}\n", s.0, s.1)))
        })?;
        let made = shines.iter().flatten().count();
        let text: String = shines.into_iter().flatten().collect();
        if !text.is_empty() {
            lists::add(&self.out, lists::SHINE, &text)?;
        }
        let glows = read(lists::GLOWS);
        let glows: Vec<Glowing> = glows.lines().filter_map(Glowing::parse).filter(|g| o.touches(&g.picture) || g.map.as_ref().is_some_and(|m| o.touches(m))).collect();
        let done = self.fan_out(&glows, |c, g| {
            let map = g.map.as_ref().and_then(|m| c.vfs.read(m));
            let made = c.vfs.read(&g.picture).filter(|_| g.map.is_some() == map.is_some()).and_then(|b| relief::glow(&b, map.as_deref(), g.colour, g.alpha));
            let Some(made) = made else { return Ok(false) };
            over::write_whole(&nvv_cooked::texture_path(&c.out, &g.name), &made)?;
            Ok(true)
        })?;
        Ok((made, done.iter().filter(|d| **d).count()))
    }

    /// An alpha-tested part's triangles that are solid in its texture, then those that need the
    /// test; the clear ones are in neither. All of them need it when few are solid: a batch
    /// more costs more than it saves.
    fn split_cutout(&mut self, part: &Part, alpha_ref: u8) -> (Vec<u32>, Vec<u32>) {
        use cutout::Look;
        let Some(path) = &part.texture else { return (Vec::new(), part.indices.clone()) };
        let common = self.common.clone();
        self.shaped_by(path);
        let coverage = common.coverage.get(path.clone(), || self.vfs.read(path).and_then(|b| cutout::Coverage::of(&b)).map(Arc::new));
        let Some(coverage) = coverage else { return (Vec::new(), part.indices.clone()) };
        let (mut solid, mut tested) = (Vec::new(), Vec::new());
        let (mut solid_area, mut tested_area) = (0.0, 0.0);
        for t in part.indices.chunks_exact(3) {
            let at = [t[0] as usize, t[1] as usize, t[2] as usize];
            if at.iter().any(|&i| i >= part.positions.len()) {
                continue;
            }
            let full = at.iter().all(|&i| part.colors.get(i).is_none_or(|c| c[3] == 255));
            let area = {
                let [a, b, c] = at.map(|i| part.positions[i]);
                let (u, v): ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
                (0..3).map(|k| (u[(k + 1) % 3] * v[(k + 2) % 3] - u[(k + 2) % 3] * v[(k + 1) % 3]).powi(2)).sum::<f32>().sqrt()
            };
            match coverage.look(at.map(|i| part.uvs.get(i).copied().unwrap_or_default()), alpha_ref) {
                Look::Clear => {}
                Look::Solid if full => {
                    solid.extend_from_slice(t);
                    solid_area += area;
                }
                _ => {
                    tested.extend_from_slice(t);
                    tested_area += area;
                }
            }
        }
        if solid_area < 0.15 * (solid_area + tested_area) {
            tested.append(&mut solid);
        }
        (solid, tested)
    }

    fn finish_batches(&mut self, batches: Batches, cell: &mut CookedCell) {
        self.stats.empty_triangles += batches.saved.empty + batches.saved.repeated;
        self.stats.buried_triangles += batches.saved.buried;
        batches.finish(cell);
        self.stats.batches += cell.batches.len();
        self.stats.vertices += cell.pages.iter().map(|p| p.vertex_count()).sum::<usize>();
        self.stats.triangles += cell.batches.iter().map(|b| b.triangles()).sum::<usize>();
        for (n, l) in self.stats.far_triangles.iter_mut().zip(1..4) {
            *n += cell.batches.iter().map(|b| b.lods[l].count as usize / 3).sum::<usize>();
        }
    }

    fn instance_fits(&self, model: &Model, p: &Placement, origin: [f32; 3]) -> bool {
        let xf = Xform::of(p);
        let corners = [model.min, model.max];
        (0..8).all(|k| {
            let c = [corners[k & 1][0], corners[(k >> 1) & 1][1], corners[(k >> 2) & 1][2]];
            let w = xf.point(c);
            nvv_cooked::fits([w[0] - origin[0], w[1] - origin[1], w[2] - origin[2]])
        })
    }

    pub fn prepare_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.out.join(nvv_cooked::EXTERIOR_DIR))?;
        std::fs::create_dir_all(self.out.join(nvv_cooked::DISTANT_DIR))?;
        std::fs::create_dir_all(self.out.join(nvv_cooked::TEXTURE_DIR))
    }

    /// Bakes one block of the horizon (`nvv_cooked::HORIZON`), 16 x 16 cells from cell (x, y):
    /// the game's level-16 land, simplified and cut along the borders of the distant squares,
    /// so that each gives way to its square whole; and the squares' tall or long shapes
    /// (towers, masts, dams, cliffs). False when there is neither.
    pub fn cook_horizon_block(&mut self, world: u32, world_name: &str, x: i32, y: i32) -> std::io::Result<bool> {
        let to = nvv_cooked::cell_path(&self.out, nvv_cooked::DISTANT_DIR, world | nvv_cooked::HORIZON, (x, y));
        if self.distant_unchanged(&to, world, std::iter::empty()) {
            return Ok(true);
        }
        const SIDE: f32 = nvv_cooked::HORIZON_CELLS as f32 * 4096.0;
        const SQUARE: f32 = nvv_cooked::LOD_CELLS as f32 * 4096.0;
        const GROUND_ERROR: f32 = nvv_cooked::HORIZON_LOD_ERRORS[0];
        const TALL: f32 = 5000.0;
        const TOWER: f32 = 2000.0;
        let corner = [x as f32 * 4096.0, y as f32 * 4096.0];
        let mut textures: Vec<String> = Vec::new();
        let mut batches = Batches::default();
        batches.detail = bake::Detail::Horizon;
        let of_square = |dx: i32, dy: i32| ((dx as u8) << 2) | dy as u8;
        let mut texture = |cooker: &mut Self, path: &Option<String>| {
            let Some(name) = path.as_ref().and_then(|p| cooker.texture_skip(p, 1)) else { return nvv_cooked::NO_TEXTURE };
            textures.iter().position(|t| *t == name).unwrap_or_else(|| {
                textures.push(name);
                textures.len() - 1
            }) as u16
        };
        let small = |(p, n, uv, c): bake::Vertex, origin: [f32; 3]| (std::array::from_fn(|k| (p[k] - origin[k]) / nvv_cooked::HORIZON_SCALE), n, uv, c);
        let read = |cooker: &mut Self, path: &str| cooker.vfs.read(path).and_then(|b| nvv_mesh::extract(&b, &cooker.schema).ok());

        let mut land: Vec<Part> = read(self, &format!("meshes\\landscape\\lod\\{world_name}\\{world_name}.level16.x{x}.y{y}.nif"))
            .into_iter()
            .flat_map(|m| m.parts)
            .filter(|p| p.texture.is_some())
            .collect();
        let mut marks: Vec<(u8, Part, Vec<u32>)> = Vec::new();
        for (dx, dy) in (0..4).flat_map(|dx| (0..4).map(move |dy| (dx, dy))) {
            let (sx, sy) = (x + dx * nvv_cooked::LOD_CELLS, y + dy * nvv_cooked::LOD_CELLS);
            let Some(m) = read(self, &format!("meshes\\landscape\\lod\\{world_name}\\blocks\\{world_name}.level4.x{sx}.y{sy}.nif")) else { continue };
            for p in m.parts {
                let seen = bake::Shapes::new(&p.indices, &p.positions).landmarks(&p.indices, &p.positions, TALL, TOWER);
                if !seen.is_empty() {
                    marks.push((of_square(dx, dy), p, seen));
                }
            }
        }
        let heights = land.iter().flat_map(|p| &p.positions).chain(marks.iter().flat_map(|(_, p, seen)| seen.iter().map(|&i| &p.positions[i as usize]))).map(|v| v[2]);
        let low = heights.fold(f32::MAX, f32::min).max(-8000.0);
        if low == f32::MAX {
            return Ok(false);
        }
        let origin = [corner[0] + SIDE * 0.5, corner[1] + SIDE * 0.5, low];
        for p in &mut land {
            for v in &mut p.positions {
                v[0] += corner[0];
                v[1] += corner[1];
            }
            let less = bake::coarser(&bake::without_skirts(&p.indices, &p.positions), &p.positions, GROUND_ERROR);
            if p.normals.len() != p.positions.len() {
                p.normals = face_normals(&p.positions, &p.indices);
            }
            let tex = texture(self, &p.texture);
            let vertex = |i: u32| {
                let i = i as usize;
                (p.positions[i], p.normals[i], p.uvs.get(i).copied().unwrap_or_default(), p.colors.get(i).copied().unwrap_or([255; 4]))
            };
            let triangles: Vec<[bake::Vertex; 3]> = less.chunks_exact(3).map(|t| [vertex(t[0]), vertex(t[1]), vertex(t[2])]).collect();
            // By the squares, and once more as a whole: one draw where no square is loaded.
            let squares = (0..4).flat_map(|dx| (0..4).map(move |dy| (dx, dy))).map(|(dx, dy)| (of_square(dx, dy), [corner[0] + dx as f32 * SQUARE, corner[1] + dy as f32 * SQUARE], SQUARE));
            for (cell, lo, size) in squares.chain([(nvv_cooked::NO_CELL, corner, SIDE)]) {
                let hi = [lo[0] + size, lo[1] + size];
                let mut cut: Vec<bake::Vertex> = triangles.iter().flat_map(|t| bake::within(t, lo, hi)).collect();
                cut.extend(bake::skirts(&cut, lo, hi));
                let key = Key::new(cell, tex, AlphaKind::Opaque, 0, Tier::TerrainBase);
                for part in cut.chunks(bake::MAX_BATCH_VERTICES / 3 * 3) {
                    let indices: Vec<u32> = (0..part.len() as u32).collect();
                    batches.add(key, part.len(), |i| small(part[i], origin), &indices, None);
                }
            }
        }
        for (cell, p, seen) in &marks {
            let tex = texture(self, &p.texture);
            let mut place: HashMap<u32, u32> = HashMap::new();
            let mut used: Vec<usize> = Vec::new();
            let indices: Vec<u32> = seen
                .iter()
                .map(|&i| {
                    *place.entry(i).or_insert_with(|| {
                        used.push(i as usize);
                        used.len() as u32 - 1
                    })
                })
                .collect();
            let vertex = |k: usize| {
                let i = used[k];
                let part = (p.positions[i], p.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]), p.uvs.get(i).copied().unwrap_or_default(), p.colors.get(i).copied().unwrap_or([255; 4]));
                small(part, origin)
            };
            batches.add(Key::new(*cell, tex, AlphaKind::Test, 128, Tier::Large).two_sided(p.two_sided), used.len(), vertex, &indices, None);
        }
        let mut cooked = CookedCell { world: world | nvv_cooked::HORIZON, grid: (x, y), origin, textures, ..Default::default() };
        self.finish_batches(batches, &mut cooked);
        let bytes = cooked.to_packed()?;
        self.stats.cell_bytes += bytes.len();
        write_file(&to, &bytes)?;
        Ok(true)
    }

    /// The distant squares (level-4 land and object blocks) the game ships for a worldspace, by
    /// their south-west cells. A small worldspace's are counted from its own corner: Freeside's
    /// begin at cell -10, not at a multiple of 4.
    pub fn lod_squares(&self, world_name: &str) -> Vec<(i32, i32)> {
        let name = world_name.to_ascii_lowercase();
        let mut out = std::collections::BTreeSet::new();
        for start in [format!("meshes\\landscape\\lod\\{name}\\{name}.level4.x"), format!("meshes\\landscape\\lod\\{name}\\blocks\\{name}.level4.x")] {
            out.extend(self.vfs.list(&start).iter().filter_map(|p| {
                let (x, y) = p[start.len()..].strip_suffix(".nif")?.split_once(".y")?;
                Some((x.parse().ok()?, y.parse().ok()?))
            }));
        }
        out.into_iter().collect()
    }

    /// Bakes the game's distant LOD for one square of 4 × 4 cells starting at cell (x, y) (x and
    /// y multiples of 4) into `lod/<world>_<x>_<y>.nvc`: the level-4 terrain chunk (one batch,
    /// normals computed, its own texture with one mip dropped) and the object block split by its
    /// segments, one batch per cell, alpha-tested at 128 (spec-notes/world.md §7). Returns false
    /// when the square has neither.
    pub fn cook_lod_square(&mut self, world: u32, world_name: &str, x: i32, y: i32) -> std::io::Result<bool> {
        let to = nvv_cooked::cell_path(&self.out, nvv_cooked::DISTANT_DIR, world, (x, y));
        // (With the trees of its cells.)
        let cells = (0..nvv_cooked::LOD_CELLS * nvv_cooked::LOD_CELLS).map(|k| (x + k % nvv_cooked::LOD_CELLS, y + k / nvv_cooked::LOD_CELLS));
        if self.distant_unchanged(&to, world, cells) {
            return Ok(true);
        }
        let corner = [x as f32 * 4096.0, y as f32 * 4096.0];
        let side = nvv_cooked::LOD_CELLS as f32 * 4096.0;
        let mut texture_names: Vec<String> = Vec::new();
        let mut texture_index: HashMap<String, u16> = HashMap::new();
        let mut batches = Batches::default();
        batches.detail = bake::Detail::Distant;
        let mut any = false;

        let terrain_path = format!("meshes\\landscape\\lod\\{world_name}\\{world_name}.level4.x{x}.y{y}.nif");
        let block_path = format!("meshes\\landscape\\lod\\{world_name}\\blocks\\{world_name}.level4.x{x}.y{y}.nif");
        let terrain = self.vfs.read(&terrain_path).and_then(|b| nvv_mesh::extract(&b, &self.schema).ok());
        let block = self.vfs.read(&block_path).and_then(|b| nvv_mesh::extract(&b, &self.schema).ok());

        let mut parts: Vec<(Part, bool)> = Vec::new();
        if let Some(m) = terrain {
            // The chunk's root is translated to the square's corner, which extract() leaves out
            // (a reference's transform replaces it), so the positions come out square-local.
            for mut p in m.parts.into_iter().filter(|p| p.texture.is_some()) {
                let local = p.positions.iter().all(|v| v[0] > -1024.0 && v[0] < side + 1024.0 && v[1] > -1024.0 && v[1] < side + 1024.0);
                if local {
                    for v in &mut p.positions {
                        v[0] += corner[0];
                        v[1] += corner[1];
                    }
                }
                if p.normals.len() != p.positions.len() {
                    p.normals = face_normals(&p.positions, &p.indices);
                }
                bake::shorten_skirts(&mut p.positions);
                parts.push((p, true));
            }
        }
        if let Some(m) = block {
            for p in m.parts {
                parts.push((p, false));
            }
        }
        if parts.is_empty() {
            return Ok(false);
        }
        // From the middle of its heights: they may span twice as much as from the lowest.
        let heights = parts.iter().flat_map(|(p, _)| p.positions.iter().map(|v| v[2])).fold((f32::MAX, f32::MIN), |r, z| (r.0.min(z), r.1.max(z)));
        let origin = [corner[0] + side * 0.5, corner[1] + side * 0.5, (heights.0 + heights.1) * 0.5];
        for (p, is_terrain) in &parts {
            let skip = if *is_terrain { 1 } else { self.skip_mips };
            let tex = match &p.texture {
                Some(path) => match self.texture_skip(path, skip) {
                    Some(name) => *texture_index.entry(name.clone()).or_insert_with(|| {
                        texture_names.push(name);
                        (texture_names.len() - 1) as u16
                    }),
                    None => nvv_cooked::NO_TEXTURE,
                },
                None => nvv_cooked::NO_TEXTURE,
            };
            let vertex = |i: usize| {
                let v = p.positions[i];
                (
                    [v[0] - origin[0], v[1] - origin[1], v[2] - origin[2]],
                    p.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    p.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                    p.colors.get(i).copied().unwrap_or([255; 4]),
                )
            };
            if *is_terrain {
                batches.add(Key::new(nvv_cooked::NO_CELL, tex, AlphaKind::Opaque, 0, Tier::TerrainBase), p.positions.len(), vertex, &p.indices, None);
                any = true;
                continue;
            }
            // Object block: one batch per segment (cell (i / 4, i mod 4), x-major), alpha-tested.
            let ranges: Vec<(u8, std::ops::Range<usize>)> = match &p.segments {
                Some(segs) => segs
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| !r.is_empty())
                    .map(|(i, r)| ((((i / 4) as u8) << 2) | (i % 4) as u8, r.clone()))
                    .collect(),
                None => vec![(nvv_cooked::NO_CELL, 0..p.indices.len() / 3)],
            };
            for (cell, tris) in ranges {
                let mut map: HashMap<u32, u32> = HashMap::new();
                let mut used: Vec<u32> = Vec::new();
                let mut idx: Vec<u32> = Vec::with_capacity(tris.len() * 3);
                for &i in &p.indices[tris.start * 3..tris.end * 3] {
                    let n = *map.entry(i).or_insert_with(|| {
                        used.push(i);
                        (used.len() - 1) as u32
                    });
                    idx.push(n);
                }
                batches.add(Key::new(cell, tex, AlphaKind::Test, 128, Tier::Large).two_sided(p.two_sided), used.len(), |k| vertex(used[k] as usize), &idx, None);
                any = true;
            }
        }
        // Trees of the square's cells as billboards, one batch group per cell, so the cells
        // that are loaded hide theirs (the game ships no tree LOD: spec-notes/speedtree.md §6).
        for dy in 0..nvv_cooked::LOD_CELLS {
            for dx in 0..nvv_cooked::LOD_CELLS {
                let Some(cell) = self.store.exterior_cell(world, x + dx, y + dy) else { continue };
                let Ok(scene) = self.store.load_scene_cell(cell) else { continue };
                let cell_index = ((dx as u8) << 2) | dy as u8;
                for pl in &scene.placements {
                    if pl.initially_disabled() {
                        continue;
                    }
                    let Some(path) = self.store.model_of(pl.base).ok().flatten() else { continue };
                    if !path.ends_with(".spt") {
                        continue;
                    }
                    let Some(model) = self.tree_model(pl.base, &path) else { continue };
                    let xf = Xform::of(pl);
                    for part in &model.parts {
                        let tex = match &part.texture {
                            // Billboards of far trees.
                            Some(path) => match self.texture(path, 1.0) {
                                Some(name) => *texture_index.entry(name.clone()).or_insert_with(|| {
                                    texture_names.push(name);
                                    (texture_names.len() - 1) as u16
                                }),
                                None => nvv_cooked::NO_TEXTURE,
                            },
                            None => nvv_cooked::NO_TEXTURE,
                        };
                        batches.add(Key::new(cell_index, tex, AlphaKind::Test, 128, Tier::Large).two_sided(true), part.positions.len(), |i| vertex_of(part, i, &xf, origin), &part.indices, None);
                        any = true;
                    }
                }
            }
        }
        if !any {
            return Ok(false);
        }
        let mut cooked = CookedCell { world, grid: (x, y), origin, textures: texture_names, ..Default::default() };
        self.finish_batches(batches, &mut cooked);
        let bytes = cooked.to_packed()?;
        self.stats.cell_bytes += bytes.len();
        write_file(&to, &bytes)?;
        Ok(true)
    }

}

/// What [`Cooker::cook_sky`] wrote.
#[derive(Debug, Default)]
pub struct SkyStats {
    pub weathers: usize,
    pub adapters: usize,
    pub cloud_textures: usize,
    pub mesh_batches: usize,
    pub mesh_triangles: usize,
}

impl<'a> Cooker<'a> {
    /// Bakes a worldspace's sky into `sky/`: `sky.txt` (climate hours, the climate's weathers
    /// with their colours, cloud layers and image-space grades per time of day, the sun's
    /// texture; `nvv_cooked::sky`) and `sky.nvc`, the game's sky dome (`atmosphere.nif`, batch
    /// cell 0) and cloud dome (`clouds.nif`, its four shapes as cells 1-4 = layers 0-3).
    pub fn cook_sky(&mut self, world: u32) -> std::io::Result<SkyStats> {
        use nvv_cooked::sky::{SkyData, SkyWeather, TIMES};
        use nvv_esm::sky as esm;
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::NotFound, what.to_string());
        let mut stats = SkyStats::default();
        let wrld = self.store.get(world)?.ok_or_else(|| bad("worldspace"))?;
        let (climate_id, image_space_id) = esm::world_sky(&wrld, &self.store.remapper(wrld.plugin));
        let clmt = self.store.get(climate_id.ok_or_else(|| bad("climate"))?)?.ok_or_else(|| bad("climate record"))?;
        let climate = esm::climate(&clmt, &self.store.remapper(clmt.plugin)).ok_or_else(|| bad("climate data"))?;
        let base = image_space_id
            .and_then(|id| self.store.get(id).ok().flatten())
            .and_then(|r| esm::image_space(&r))
            .unwrap_or_default();
        let mut sky = SkyData { sunrise: climate.sunrise, sunset: climate.sunset, ..Default::default() };
        sky.sun_texture = climate.sun_texture.as_deref().and_then(|p| self.texture_skip(p, 0));
        sky.glare_texture = climate.glare_texture.as_deref().and_then(|p| self.texture_skip(p, 1));
        sky.moons = climate.moons;
        if sky.has_moon() {
            sky.moon_textures = nvv_cooked::sky::MOON_PHASES.map(|p| self.texture_skip(&format!(r"textures\sky\{p}.dds"), 0));
        }
        // Every weather of the load order (the winning records): the climate's, the
        // regions' and those scripts ask for (ForceWeather, SetWeather) alike.
        let mut ids: Vec<u32> = self.store.of_type(b"WTHR").map(|l| l.form_id).collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let Some(rec) = self.store.get(id)? else { continue };
            let Some(w) = esm::weather(&rec, &self.store.remapper(rec.plugin)) else { continue };
            let gate = climate.weathers.iter().find(|c| c.weather == id).map(|c| c.global);
            // DATA's fourth byte, Trans Delta: 30 s x it / 255 [NVForever fnv_world::sky,
            // a hypothesis; every New Vegas weather stores 255].
            let trans = rec.find(b"DATA").and_then(|d| d.get(3).copied()).unwrap_or(255);
            let mut grades: [_; TIMES] = std::array::from_fn(|t| to_grade(&base, t));
            for (t, &id) in w.adapters.iter().enumerate() {
                if id == 0 {
                    continue;
                }
                if let Some(a) = self.store.get(id)?.and_then(|r| esm::adapter(&r)) {
                    grades[t] = to_grade(&base.adapt(&a), t);
                    stats.adapters += 1;
                }
            }
            let mut cloud_textures: [Option<String>; 4] = Default::default();
            for (l, path) in w.cloud_textures.iter().enumerate() {
                // `sky\alpha.dds` is the empty layer.
                if let Some(p) = path.as_deref().filter(|p| !p.ends_with(r"\alpha.dds")) {
                    cloud_textures[l] = self.texture_skip(p, 1);
                    stats.cloud_textures += cloud_textures[l].is_some() as usize;
                }
            }
            sky.weathers.push(SkyWeather {
                name: w.edid.clone().unwrap_or_else(|| format!("{id:08X}")),
                id,
                transition: 30.0 * f32::from(trans) / 255.0,
                night_only: gate.is_some_and(|g| g != 0),
                colors: w.colors,
                six_times: w.six_times,
                cloud_textures,
                cloud_colors: w.cloud_colors,
                grades,
                fog: [w.fog[0], w.fog[1], w.fog[2], w.fog[3]],
                fog_power: [w.fog[4], w.fog[5]],
                cloud_speeds: w.cloud_speeds,
                glare: w.glare,
            });
            stats.weathers += 1;
        }
        sky.climate = climate.weathers.iter().map(|c| nvv_cooked::sky::Choice { weather: c.weather, chance: c.chance, global: c.global }).collect();
        let dir = self.out.join("sky");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("sky.txt"), sky.write())?;
        std::fs::write(self.out.join(nvv_cooked::emittance::FILE), nvv_cooked::emittance::write(&self.emittance_sources().0))?;

        // Domes: model space as stored (about 500 units across), drawn around the camera.
        let mut batches = Batches::default();
        let identity = Xform { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], s: 1.0, t: [0.0; 3] };
        for (path, first_cell) in [(r"meshes\sky\atmosphere.nif", 0u8), (r"meshes\sky\clouds.nif", 1u8)] {
            let model = self.model(path).ok_or_else(|| bad(path))?;
            for (i, part) in model.parts.iter().enumerate() {
                let key = Key::new(first_cell + i as u8, nvv_cooked::NO_TEXTURE, AlphaKind::Blend, 0, Tier::Large).two_sided(true);
                batches.add(key, part.positions.len(), |k| vertex_of(part, k, &identity, [0.0; 3]), &part.indices, None);
            }
        }
        // The night's stars, their parts with their own textures; thin towards the horizon as
        // the original's shader has them (it reads the height over the eye by 1/17)
        // [fnv_decomp SKYSHORIZFADE, vertex constant 0x3d70f0f1].
        let mut textures = Vec::new();
        if let Some(model) = self.model(r"meshes\sky\stars.nif") {
            for part in &model.parts {
                let Some(name) = part.texture.as_ref().and_then(|t| self.star_texture(t)) else { continue };
                let tex = textures.iter().position(|t| *t == name).unwrap_or_else(|| {
                    textures.push(name);
                    textures.len() - 1
                }) as u16;
                let key = Key::new(nvv_cooked::sky::STARS_CELL, tex, AlphaKind::Blend, 0, Tier::Large).two_sided(true);
                let faded = |k: usize| {
                    let mut v = vertex_of(part, k, &identity, [0.0; 3]);
                    v.3[3] = (v.3[3] as f32 * (v.0[2] / 17.0).clamp(0.0, 1.0)) as u8;
                    v
                };
                batches.add(key, part.positions.len(), faded, &part.indices, None);
            }
        }
        let mut cooked = CookedCell { world, textures, ..Default::default() };
        batches.finish(&mut cooked);
        stats.mesh_batches = cooked.batches.len();
        stats.mesh_triangles = cooked.batches.iter().map(|b| b.triangles()).sum();
        std::fs::write(dir.join("sky.nvc"), cooked.to_packed()?)?;
        Ok(stats)
    }
}

/// What [`Cooker::cook_water`] wrote.
#[derive(Debug, Default)]
pub struct WaterStats {
    pub cells_with_water: usize,
    pub cells_written: usize,
    pub types: usize,
}

impl<'a> Cooker<'a> {
    /// Writes `water/water.txt` for a worldspace: its water types and every exterior cell
    /// whose water surface lies above some of its land (`nvv_cooked::water`).
    pub fn cook_water(&mut self, world: u32) -> std::io::Result<WaterStats> {
        use nvv_cooked::water::{WaterCell, WaterData};
        use nvv_esm::sky as esm;
        let mut stats = WaterStats::default();
        let wrld = self.store.get(world)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "worldspace"))?;
        let (default_height, default_type) = esm::world_water(&wrld, &self.store.remapper(wrld.plugin));
        let mut data = WaterData::default();
        let mut type_index: HashMap<u32, Option<u16>> = HashMap::new();
        let mut depth = nvv_cooked::water::DepthMap { tiles: Vec::new() };
        // Each cell's water and the land under it: read on many threads, put together in the cells' order.
        let store = &*self.store;
        let wet = |&(x, y): &(i32, i32)| -> std::io::Result<Option<(f32, u32, Option<Box<[f32]>>)>> {
            let Some(cell) = store.exterior_cell(world, x, y) else { return Ok(None) };
            let rec = store.read(&cell.record)?;
            let info = nvv_esm::typed::cell_info(&rec);
            if info.flags & 2 == 0 {
                return Ok(None);
            }
            // XCLW 3.4e38 means "no height of its own" [observed: NVForever world.md].
            let height = info.water_height.filter(|h| *h < 1e30).or(default_height);
            let ty = esm::cell_water_type(&rec, &store.remapper(rec.plugin)).or(default_type);
            let (Some(height), Some(ty)) = (height, ty) else { return Ok(Some((f32::MIN, 0, None))) };
            Ok(Some((height, ty, store.load_scene_cell(cell)?.land.and_then(|l| l.heights))))
        };
        let grid: Vec<(i32, i32)> = (-64..64).flat_map(|y| (-64..64).map(move |x| (x, y))).collect();
        for ((x, y), found) in grid.iter().copied().zip(shared::each(&grid, wet)) {
            let Some((height, ty, heights)) = found? else { continue };
            stats.cells_with_water += 1;
            if ty == 0 || heights.as_ref().is_some_and(|h| h.iter().copied().fold(f32::MAX, f32::min) >= height) {
                continue; // none, or under the land everywhere
            }
            let look = match type_index.get(&ty) {
                Some(known) => *known,
                None => {
                    let look = self.water_look(ty)?.map(|l| {
                        data.types.push(l);
                        (data.types.len() - 1) as u16
                    });
                    type_index.insert(ty, look);
                    look
                }
            };
            let Some(look) = look else { continue };
            data.cells.push(WaterCell { grid: (x, y), height, look });
            depth.tiles.extend(nvv_cooked::water::DepthMap::tile(heights.as_deref(), height));
        }
        stats.cells_written = data.cells.len();
        stats.types = data.types.len();
        let dir = self.out.join("water");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("water.txt"), data.write())?;
        std::fs::write(self.out.join(nvv_cooked::water::DepthMap::FILE), depth.write())?;
        Ok(stats)
    }

    /// A water type (WATR) as the Vita draws it, its noise texture cooked.
    fn water_look(&mut self, ty: u32) -> std::io::Result<Option<nvv_cooked::water::WaterLook>> {
        let Some(w) = self.store.get(ty)?.and_then(|r| nvv_esm::sky::water_type(&r)) else { return Ok(None) };
        let noise_texture = w.noise_texture.as_deref().and_then(|p| self.texture_skip(p, 0));
        Ok(Some(nvv_cooked::water::WaterLook {
            name: w.edid.clone().unwrap_or_else(|| format!("{ty:08X}")),
            shallow: w.shallow,
            deep: w.deep,
            reflection: w.reflection,
            reflective: w.reflective,
            reflectivity: w.reflectivity,
            fresnel: w.fresnel,
            fog_amount: w.fog[2],
            shininess: w.shininess,
            noise_texture,
            noise_uv_scale: w.noise_uv_scale,
            wind_direction: w.wind_direction,
            wind_speed: w.wind_speed,
        }))
    }

    /// Whether the model of `base` has a shape that multiplies the picture.
    pub fn multiplies(&mut self, base: u32) -> bool {
        let Some(path) = self.store.model_of(base).ok().flatten().filter(|p| !p.ends_with(".spt")) else { return false };
        self.model_of(base, &path).is_some_and(|m| m.parts.iter().any(|p| p.alpha == Some(Alpha::Multiply)))
    }

    /// Whether the model of `base` has a shape with a view-angle falloff.
    pub fn falls_off(&mut self, base: u32) -> bool {
        let Some(path) = self.store.model_of(base).ok().flatten().filter(|p| !p.ends_with(".spt")) else { return false };
        self.model_of(base, &path).is_some_and(|m| m.parts.iter().any(|p| p.falloff.is_some()))
    }

    /// Whether the model of `base` has glow cards (`nvv_mesh::cards`).
    pub fn has_cards(&mut self, base: u32) -> bool {
        let Some(path) = self.store.model_of(base).ok().flatten().filter(|p| !p.ends_with(".spt")) else { return false };
        if let Some(&known) = self.carded.get(&path) {
            return known;
        }
        let has = self.vfs.read(&path).and_then(|b| nvv_mesh::cards::cards(&b, &self.schema).ok()).is_some_and(|c| !c.is_empty());
        self.carded.insert(path, has);
        has
    }

    /// Whether `base` is a placeable water (PWAT).
    pub fn is_pool(&self, base: u32) -> bool {
        self.store.get(base).ok().flatten().is_some_and(|b| &b.header.sig == b"PWAT")
    }

    /// Writes `water/placed.txt`: every placed water of the game with its water type (PWAT
    /// DNAM: flags, then the WATR [documented: xEdit]), its surface (the model's shapes) and
    /// the box swum in (the model's phantoms on the Water layer, NVForever fnv-phys
    /// water.rs). Returns the places that hold one, and how many there are.
    pub fn cook_pools(&mut self) -> std::io::Result<(std::collections::HashSet<nvv_cooked::interiors::Place>, usize)> {
        use nvv_cooked::interiors::Place;
        use nvv_cooked::water::{Pool, WaterData};
        const WATER_LAYER: u8 = 11;
        let store = self.store;
        let mut data = WaterData::default();
        let mut looks: HashMap<(u32, bool), Option<u16>> = HashMap::new();
        let mut boxes: HashMap<String, Vec<([f32; 3], [f32; 3])>> = HashMap::new();
        for cell in &store.cells {
            for rec in store.load_cell(cell)?.records.iter().filter(|r| &r.header.sig == b"REFR") {
                let Some(p) = nvv_esm::typed::placement(rec, &store.remapper(rec.plugin)) else { continue };
                if p.deleted() || !self.is_pool(p.base) {
                    continue;
                }
                let Some(base) = store.get(p.base)? else { continue };
                let Some(dnam) = base.find(b"DNAM").filter(|d| d.len() >= 8) else { continue };
                let word = |o: usize| u32::from_le_bytes([dnam[o], dnam[o + 1], dnam[o + 2], dnam[o + 3]]);
                let (reflects, ty) = (word(0) & 1 != 0, store.remapper(base.plugin)(word(4)));
                let look = match looks.get(&(ty, reflects)) {
                    Some(l) => *l,
                    None => {
                        let look = self.water_look(ty)?.map(|mut l| {
                            // One that does not set "Reflects" shows only the water's body
                            // (NVForever sky.rs `placeable_water_reflects`).
                            if !reflects {
                                (l.reflective, l.reflectivity, l.fresnel, l.reflection) = (false, 0.0, 0.0, l.deep);
                            }
                            data.types.push(l);
                            (data.types.len() - 1) as u16
                        });
                        looks.insert((ty, reflects), look);
                        look
                    }
                };
                let (Some(look), Some(path)) = (look, nvv_esm::typed::model_path(&base)) else { continue };
                let Some(model) = self.model(&path) else { continue };
                if !boxes.contains_key(&path) {
                    let found = self.vfs.read(&path).and_then(|bytes| {
                        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)).ok()?;
                        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
                        let (_, phantoms, _) = fnv_collide::nif::collision_and_phantoms(&file, &dec);
                        Some(phantoms.iter().filter(|o| o.layer == WATER_LAYER).map(|o| o.root_bounds()).filter(|b| b.is_valid()).map(|b| (b.center(), b.extent().map(|v| v / 2.0))).collect())
                    });
                    boxes.insert(path.clone(), found.unwrap_or_default());
                }
                let xf = Xform::of(&p);
                let corners: Vec<[f32; 3]> = model.parts.iter().flat_map(|part| part.indices.iter().map(|&i| xf.point(part.positions[i as usize]))).collect();
                let r = p.rotation();
                let volumes = boxes[&path].clone();
                // Its surface goes with the first volume; more volumes only hold water.
                for (k, (centre, half)) in volumes.iter().copied().chain(volumes.is_empty().then_some(([0.0; 3], [0.0; 3]))).enumerate() {
                    data.pools.push(Pool {
                        form_id: p.form_id,
                        place: if cell.world == 0 { Place::Interior(cell.form_id) } else { Place::Exterior(cell.world) },
                        look,
                        off: p.initially_disabled(),
                        centre: xf.point(centre),
                        rotation: std::array::from_fn(|i| r[i / 3][i % 3]),
                        half: half.map(|v| v * p.scale),
                        corners: if k == 0 { corners.clone() } else { Vec::new() },
                    });
                }
            }
        }
        data.pools.sort_by_key(|p| p.form_id);
        let dir = self.out.join("water");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("placed.txt"), data.write())?;
        Ok((data.pools.iter().map(|p| p.place).collect(), data.pools.len()))
    }
}

/// What [`Cooker::cook_interiors`] wrote.
#[derive(Debug, Default)]
pub struct InteriorStats {
    pub interiors: usize,
    pub doors: usize,
    pub bytes: usize,
    pub out_of_range: usize,
    pub lights: usize,
}

impl InteriorStats {
    pub fn add(&mut self, o: &InteriorStats) {
        self.interiors += o.interiors;
        self.doors += o.doors;
        self.bytes += o.bytes;
        self.out_of_range += o.out_of_range;
        self.lights += o.lights;
    }
}

/// An interior's light, summed per vertex at cook time in display values: ambient, the
/// directional colour × N·L, and each light's colour × fade × (1 − (d / r)²) × N·L, times the
/// vertex colour [hypothesis fitted to the original's frames: NVForever world.md "Light on
/// surfaces in display values", "Lights (LIGH DATA)"]. Stored at 1 / LIGHT_BAKE_SCALE.
struct LightBake {
    ambient: [f32; 3],
    directional: [f32; 3],
    dir: [f32; 3],
    /// (position, radius, colour × fade / 255)
    lights: Vec<([f32; 3], f32, [f32; 3])>,
}

impl LightBake {
    fn lit(&self, p: [f32; 3], n: [f32; 3], c: [u8; 4]) -> [u8; 4] {
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let mut sum = self.ambient;
        let nd = dot(n, self.dir).max(0.0);
        for k in 0..3 {
            sum[k] += self.directional[k] * nd;
        }
        for (lp, r, col) in &self.lights {
            let d = [lp[0] - p[0], lp[1] - p[1], lp[2] - p[2]];
            let d2 = dot(d, d);
            if d2 >= r * r {
                continue;
            }
            let len = d2.sqrt().max(1e-3);
            let nl = (dot(n, d) / len).max(0.0);
            let att = 1.0 - d2 / (r * r);
            for k in 0..3 {
                sum[k] += col[k] * att * nl;
            }
        }
        let s = nvv_cooked::interiors::LIGHT_BAKE_SCALE;
        let ch = |k: usize| ((c[k] as f32) * (sum[k] / s).min(1.0)).round().clamp(0.0, 255.0) as u8;
        [ch(0), ch(1), ch(2), c[3]]
    }
}

/// Direction towards an interior's directional light from XCLL's rotations (degrees): xy about
/// the vertical, z up from the horizontal [hypothesis].
fn interior_light_dir(xy: i32, z: i32) -> [f32; 3] {
    let (yaw, pitch) = ((xy as f32).to_radians(), (z as f32).to_radians());
    let v = [pitch.cos() * yaw.sin(), pitch.cos() * yaw.cos(), pitch.sin().abs().max(0.2)];
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

/// A reference's teleport: destination door, arrival position, arrival z rotation.
fn teleport(r: &nvv_esm::RecordData, remap: &dyn Fn(u32) -> u32) -> Option<(u32, [f32; 3], f32)> {
    let t = r.find(b"XTEL").filter(|t| t.len() >= 28)?;
    let f = |o: usize| f32::from_le_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]);
    let dest = remap(u32::from_le_bytes([t[0], t[1], t[2], t[3]]));
    Some((dest, [f(4), f(8), f(12)], f(24)))
}

/// The references, in small letters, a script's source moves the player to.
fn player_moves(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.to_ascii_lowercase().lines() {
        let line = line.split(';').next().unwrap_or("");
        for who in ["player.", "playerref."] {
            for (i, _) in line.match_indices(who) {
                if line[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some(to) = line[i + who.len()..].strip_prefix("moveto") else { continue };
                let name: String = to.trim_start().trim_start_matches(['"', ',']).chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if !name.is_empty() && to.starts_with(|c: char| !c.is_alphanumeric()) {
                    out.push(name);
                }
            }
        }
    }
    out
}

impl<'a> Cooker<'a> {
    /// Every reference's place: the interior cell holding it, or the worldspace whose
    /// persistent cell holds it (a door's destination is a persistent reference
    /// [documented: xEdit REFR XTEL]). A door leading to another worldspace (Freeside's gates,
    /// The Strip's) thus leads there, not into the worldspace it stands in.
    pub fn ref_places(&self) -> std::io::Result<HashMap<u32, nvv_cooked::interiors::Place>> {
        use nvv_cooked::interiors::Place;
        let mut out: HashMap<u32, Place> = HashMap::new();
        for c in self.store.cells.iter().filter(|c| c.world == 0) {
            for r in self.store.load_cell(c)?.records {
                out.insert(r.header.form_id, Place::Interior(c.form_id));
            }
        }
        let worlds: std::collections::BTreeSet<u32> = self.store.cells.iter().filter(|c| c.world != 0).map(|c| c.world).collect();
        for w in worlds {
            for c in self.store.persistent_cells(w).collect::<Vec<_>>() {
                for r in self.store.load_cell(c)?.records {
                    out.insert(r.header.form_id, Place::Exterior(w));
                }
            }
        }
        Ok(out)
    }

    /// The interiors scripts move the player to (`player.MoveTo <reference>`): Mr. House's
    /// control room and the Lucky 38's basement (their lift's script), Gomorrah's third floor,
    /// the endings' slide room [observed: FalloutNV.esm]. No door leads there, and each is
    /// needed to finish the game.
    fn script_interiors(&self) -> std::io::Result<Vec<u32>> {
        let mut names: std::collections::HashSet<String> = Default::default();
        for sig in [b"SCPT", b"QUST", b"INFO", b"PACK", b"TERM"] {
            for loc in self.store.of_type(sig).collect::<Vec<_>>() {
                self.store.read(&loc)?.visit(|s, d| {
                    if s == b"SCTX" {
                        names.extend(player_moves(&String::from_utf8_lossy(d)));
                    }
                })?;
            }
        }
        let mut out = Vec::new();
        for c in self.store.cells.iter().filter(|c| c.world == 0) {
            if self.store.load_cell(c)?.records.iter().any(|r| r.edid().is_some_and(|e| names.contains(&e.to_ascii_lowercase()))) {
                out.push(c.form_id);
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// The doors of a place: (door, its position, destination door, arrival position and
    /// z rotation). Outside, those of the worldspace's persistent cells.
    fn doors_of(&self, place: nvv_cooked::interiors::Place) -> std::io::Result<Vec<(Placement, u32, [f32; 3], f32)>> {
        use nvv_cooked::interiors::Place;
        let cells: Vec<&nvv_esm::Cell> = match place {
            Place::Interior(c) => self.store.cell(c).into_iter().collect(),
            Place::Exterior(w) => self.store.persistent_cells(w).collect(),
        };
        let mut out = Vec::new();
        for c in cells {
            for r in self.store.load_cell(c)?.records {
                let remap = self.store.remapper(r.plugin);
                let Some((dest, dest_pos, dest_rot_z)) = teleport(&r, &remap) else { continue };
                let Some(p) = nvv_esm::typed::placement(&r, &remap).filter(|p| !p.deleted()) else { continue };
                out.push((p, dest, dest_pos, dest_rot_z));
            }
        }
        Ok(out)
    }

    /// The worldspaces reached through doors from `start`'s exterior (through interiors and
    /// other worldspaces), those whose parent (WNAM) is `start` [observed: Freeside, The
    /// Strip, Boulder City Ruins, the Lucky 38's and Caesar's worldspaces have WastelandNV
    /// as parent; the DLC's worlds are reached by their quests' scripts]. In the order found.
    pub fn reachable_worlds(&self, start: u32, dlc: bool) -> std::io::Result<Vec<u32>> {
        use nvv_cooked::interiors::Place;
        let places = self.ref_places()?;
        // The add-ons' worldspaces (Dead Money's Sierra Madre, Honest Hearts' Zion, Old World
        // Blues' Big MT, Lonesome Road's Divide): their quests' scripts move the player there,
        // so each is a root of its own; their test maps are left out.
        let dlc_world = |w: u32| {
            dlc && (w >> 24) != 0
                && !self.store.get(w).ok().flatten().and_then(|r| r.edid()).unwrap_or_default().to_ascii_lowercase().contains("test")
                && self.store.cells.iter().any(|c| c.world == w && c.grid.is_some())
        };
        let roots: Vec<u32> = if dlc {
            let all: std::collections::BTreeSet<u32> = self.store.cells.iter().filter(|c| c.world != 0).map(|c| c.world).collect();
            all.into_iter().filter(|&w| dlc_world(w)).collect()
        } else {
            Vec::new()
        };
        let child = |w: u32| {
            self.store
                .get(w)
                .ok()
                .flatten()
                .and_then(|r| r.find(b"WNAM"))
                .filter(|b| b.len() >= 4)
                .map(|b| self.store.remapper(self.store.get(w).ok().flatten().map_or(0, |r| r.plugin))(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
                == Some(start)
        };
        let mut seen: std::collections::HashSet<Place> = std::iter::once(start).chain(roots.iter().copied()).map(Place::Exterior).collect();
        let mut queue: std::collections::VecDeque<Place> = std::iter::once(start).chain(roots.iter().copied()).map(Place::Exterior).collect();
        let mut worlds: Vec<u32> = roots.clone();
        while let Some(p) = queue.pop_front() {
            for (_, dest, ..) in self.doors_of(p)? {
                let Some(&to) = places.get(&dest) else { continue };
                if let Place::Exterior(w) = to {
                    if w != start && !child(w) && !dlc_world(w) {
                        continue;
                    }
                    if w != start && !worlds.contains(&w) {
                        worlds.push(w);
                    }
                }
                if seen.insert(to) {
                    queue.push_back(to);
                }
            }
        }
        Ok(worlds)
    }

    /// The exterior cells of worldspace `world` worth cooking: those holding a reference
    /// (not only their landscape and navmesh), and the ring of cells around them (the land
    /// the edge looks out on).
    pub fn world_cells(&self, world: u32) -> std::io::Result<Vec<(i32, i32)>> {
        let mut held: std::collections::HashSet<(i32, i32)> = Default::default();
        for c in self.store.cells.iter().filter(|c| c.world == world) {
            let Some(g) = c.grid else { continue };
            if self.store.load_cell(c)?.records.iter().any(|r| !matches!(&r.header.sig, b"LAND" | b"NAVM" | b"PGRD")) {
                held.insert(g);
            }
        }
        let mut out: std::collections::BTreeSet<(i32, i32)> = Default::default();
        for &(x, y) in &held {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if self.store.exterior_cell(world, x + dx, y + dy).is_some() {
                        out.insert((x + dx, y + dy));
                    }
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    /// A worldspace's Editor ID and the name the game shows.
    pub fn world_info(&self, world: u32) -> nvv_cooked::worlds::WorldInfo {
        let r = self.store.get(world).ok().flatten();
        let edid = r.as_ref().and_then(|r| r.edid()).unwrap_or_else(|| format!("{world:08X}"));
        let name = r.as_ref().and_then(|r| r.find(b"FULL")).map(|b| nvv_cooked::text::decode_z(&b).trim().to_string()).unwrap_or_default();
        // The world map projection: ONAM's scale and offsets, NAM0 / NAM9's centre
        // [NVForever pipboy.md, World Map; documented: xEdit wbWorldMapOffset].
        let f = |b: &[u8], o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let two = |sig: &[u8; 4]| r.as_ref().and_then(|r| r.find(sig)).filter(|b| b.len() >= 8).map(|b| (f(&b, 0), f(&b, 4)));
        let onam = r.as_ref().and_then(|r| r.find(b"ONAM")).filter(|b| b.len() >= 12).map(|b| (f(&b, 0), f(&b, 4), f(&b, 8))).unwrap_or((1.0, 0.0, 0.0));
        let (cx, cy) = match (two(b"NAM0"), two(b"NAM9")) {
            (Some(a), Some(b)) => ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
            _ => (0.0, 0.0),
        };
        // The map's root: up the parents (WNAM) while "Use Map Data" (PNAM bit 2) is set
        // [NVForever pipboy.md, World Map].
        let mut root = world;
        for _ in 0..8 {
            let Some(rec) = self.store.get(root).ok().flatten() else { break };
            let uses_parent_map = rec.find(b"PNAM").is_some_and(|b| !b.is_empty() && b[0] & 4 != 0);
            let parent = rec.find(b"WNAM").filter(|b| b.len() >= 4).map(|b| self.store.remapper(rec.plugin)(u32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            match parent {
                Some(p) if uses_parent_map && p != root => root = p,
                _ => break,
            }
        }
        nvv_cooked::worlds::WorldInfo { id: world, edid, name, map: [onam.0, onam.1, onam.2, cx, cy], root }
    }

    /// Each worldspace's climate for the sky (`sky/climate_<world>.txt`: its `sun` and
    /// `climate` lines as `sky.txt` writes them): its own CNAM, else its parents' [documented:
    /// xEdit WRLD CNAM, the parent's "Use Climate"]. The Sierra Madre's red cloud, the
    /// Divide's ash storms, Zion's and Big MT's skies. Returns how many were written.
    pub fn cook_world_climates(&mut self, worlds: &[u32]) -> std::io::Result<usize> {
        use nvv_esm::sky as esm;
        let dir = self.out.join("sky");
        std::fs::create_dir_all(&dir)?;
        let mut n = 0;
        for &w in worlds {
            let mut at = w;
            let mut climate_id = None;
            for _ in 0..8 {
                let Some(rec) = self.store.get(at).ok().flatten() else { break };
                let (c, _) = esm::world_sky(&rec, &self.store.remapper(rec.plugin));
                if c.is_some() {
                    climate_id = c;
                    break;
                }
                match rec.find(b"WNAM").filter(|b| b.len() >= 4).map(|b| self.store.remapper(rec.plugin)(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))) {
                    Some(p) if p != at => at = p,
                    _ => break,
                }
            }
            let Some(clmt) = climate_id.and_then(|id| self.store.get(id).ok().flatten()) else { continue };
            let Some(c) = esm::climate(&clmt, &self.store.remapper(clmt.plugin)) else { continue };
            let sky = nvv_cooked::sky::SkyData {
                sunrise: c.sunrise,
                sunset: c.sunset,
                climate: c.weathers.iter().map(|x| nvv_cooked::sky::Choice { weather: x.weather, chance: x.chance, global: x.global }).collect(),
                ..Default::default()
            };
            std::fs::write(dir.join(format!("climate_{w:08X}.txt")), sky.write())?;
            n += 1;
        }
        Ok(n)
    }

    /// A worldspace's map picture (WRLD ICON), lower case.
    pub fn world_icon(&self, w: u32) -> Option<String> {
        let r = self.store.get(w).ok().flatten()?;
        r.find(b"ICON").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| (b as char).to_ascii_lowercase()).collect::<String>()).filter(|s| !s.is_empty())
    }

    /// Writes a map root's picture and corners for the Pip-Boy (`map/<root>.dds`,
    /// `map/<root>.txt`, as `cook_map` writes the Mojave's `worldmap.dds` and `map.txt`).
    pub fn cook_root_map(&mut self, root: u32) -> std::io::Result<String> {
        let w = self.store.get(root)?.ok_or_else(|| std::io::Error::other("no worldspace"))?;
        let icon = w.find(b"ICON").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>()).ok_or_else(|| std::io::Error::other("no ICON"))?;
        let mnam = w.find(b"MNAM").filter(|m| m.len() >= 16).ok_or_else(|| std::io::Error::other("no MNAM"))?;
        let i32_at = |o: usize| i32::from_le_bytes([mnam[o], mnam[o + 1], mnam[o + 2], mnam[o + 3]]);
        let i16_at = |o: usize| i16::from_le_bytes([mnam[o], mnam[o + 1]]);
        let path = format!("textures\\{}", icon.to_ascii_lowercase().replace('/', "\\").trim_start_matches("textures\\"));
        let bytes = self.vfs.read(&path).ok_or_else(|| std::io::Error::other(format!("missing {path}")))?;
        let dir = self.out.join("map");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{root:08X}.dds")), &bytes)?;
        std::fs::write(dir.join(format!("{root:08X}.txt")), format!("usable {} {}\ncells {} {} {} {}\n", i32_at(0), i32_at(4), i16_at(8), i16_at(10), i16_at(12), i16_at(14)))?;
        Ok(format!("{path} ({} bytes)", bytes.len()))
    }

    /// The map markers of worldspaces other than the Mojave (`places_worlds.txt`:
    /// `W<world> x y z name`), as `cook_places` writes the Mojave's.
    pub fn cook_world_places(&mut self, worlds: &[u32]) -> std::io::Result<usize> {
        let mut text = String::new();
        let mut types = String::new();
        let mut n = 0;
        for &w in worlds {
            let mut places = Vec::new();
            for c in self.store.persistent_cells(w).collect::<Vec<_>>() {
                for r in self.store.load_cell(c)?.records {
                    if r.find(b"XMRK").is_none() {
                        continue;
                    }
                    let Some(name) = r.find(b"FULL").map(|d| nvv_cooked::text::decode_z(&d)) else { continue };
                    let Some(p) = nvv_esm::typed::placement(&r, &self.store.remapper(r.plugin)).filter(|p| !p.deleted()) else { continue };
                    if !name.trim().is_empty() {
                        places.push((name.trim().to_string(), p.pos, marker_type(&r)));
                    }
                }
            }
            places.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, p, t) in &places {
                types += &format!("{:.0} {:.0} {t}\n", p[0], p[1]);
            }
            for (name, p, _) in &places {
                text += &format!("W{w:08X} {:.0} {:.0} {:.0} {}\n", p[0], p[1], p[2], name);
            }
            n += places.len();
        }
        std::fs::write(self.out.join(nvv_cooked::worlds::PLACES_FILE), text)?;
        // Their types, after the Mojave's (`cook_places` writes the file first).
        let path = self.out.join(MARKER_TYPES_FILE);
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(path, before + &types)?;
        Ok(n)
    }

    /// The lamps of the cooked interiors for the detection light at run time
    /// (`interiors/lights.txt`: `<cell> <x> <y> <z> <radius> <brightest channel 0-1>
    /// <r> <g> <b>`; the colours light what moves in the room, `nvv_render::lamps`), the
    /// lights the interiors' bake counts. Returns how many.
    ///
    /// Those a script turns on or off go to `interiors/switched.txt` instead, in the outdoor
    /// lamps' format ([`Cooker::cook_outdoor_lamps`]): lit at run time, out of the bake.
    pub fn cook_interior_lamps(&mut self) -> std::io::Result<usize> {
        let ids: Vec<u32> = std::fs::read_to_string(self.out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let mut text = String::new();
        let mut switched = String::new();
        let mut n = 0;
        for id in ids {
            let Some(cell) = self.store.cell(id) else { continue };
            let scene = self.store.load_scene_cell(cell)?;
            for p in &scene.placements {
                let Some(li) = self.store.get(p.base)?.and_then(|r| nvv_esm::typed::light(&r)) else { continue };
                let radius = li.placed_radius(p.radius);
                if !li.shines() || radius <= 0.0 {
                    continue;
                }
                let k = li.fade.max(0.0) / 255.0;
                let (by_script, off) = self.lamp_switch(p, &scene.placements);
                if by_script {
                    let [r, g, b] = [0, 1, 2].map(|i| li.color[i] as f32 * k);
                    switched += &format!("{id:08X} {:.0} {:.0} {:.0} {radius:.0} {r:.3} {g:.3} {b:.3} {:08X} {} {}\n", p.pos[0], p.pos[1], p.pos[2], p.form_id, u8::from(off), self.lamp_region(p.emittance));
                    continue;
                }
                if off {
                    continue;
                }
                let c = li.color.iter().map(|&c| c as f32 * k).fold(0.0f32, f32::max).min(1.0);
                let [r, g, b] = [0, 1, 2].map(|i| li.color[i] as f32 * k);
                text += &format!("{id:08X} {:.0} {:.0} {:.0} {:.0} {:.3} {r:.3} {g:.3} {b:.3}\n", p.pos[0], p.pos[1], p.pos[2], radius, c);
                n += 1;
            }
        }
        std::fs::write(self.out.join("interiors").join("lights.txt"), text)?;
        std::fs::write(self.out.join("interiors").join("switched.txt"), switched)?;
        Ok(n)
    }

    /// The lamps outdoors, not baked into the ground they light (`world/lights.txt`:
    /// `<world> <x> <y> <z> <radius> <r> <g> <b> <reference> <1 when it starts disabled>
    /// <the region it shines like, a line of `sky/emittance.txt`, 0: none>`):
    /// `nvv_render::lamps` lights the nearest at run time. Returns how many.
    pub fn cook_outdoor_lamps(&mut self) -> std::io::Result<usize> {
        let mut text = String::new();
        let mut n = 0;
        let store = self.store;
        for cell in store.cells.iter().filter(|c| c.world != 0) {
            for p in store.load_scene_cell(cell)?.placements.iter().filter(|p| !p.deleted()) {
                let Some(li) = store.get(p.base)?.and_then(|r| nvv_esm::typed::light(&r)) else { continue };
                let radius = li.placed_radius(p.radius);
                if !li.shines() || radius <= 0.0 || li.fade <= 0.0 {
                    continue;
                }
                let [r, g, b] = [0, 1, 2].map(|i| li.color[i] as f32 * li.fade / 255.0);
                text += &format!("{:08X} {:.0} {:.0} {:.0} {radius:.0} {r:.3} {g:.3} {b:.3} {:08X} {} {}\n", cell.world, p.pos[0], p.pos[1], p.pos[2], p.form_id, u8::from(p.initially_disabled()), self.lamp_region(p.emittance));
                n += 1;
            }
        }
        std::fs::create_dir_all(self.out.join("world"))?;
        std::fs::write(self.out.join("world").join("lights.txt"), text)?;
        Ok(n)
    }

    /// Whether a script turns the lamp `p` on or off (it, its base's script, or what its
    /// enabling follows, `actors/script_toggled.txt`), and whether it is out at the start:
    /// one with an enable parent among `all` has the parent's state or the opposite.
    pub fn lamp_switch(&self, p: &Placement, all: &[Placement]) -> (bool, bool) {
        let (mut at, mut flip, mut by_script) = (*p, false, false);
        for _ in 0..8 {
            by_script |= self.script_toggled.has(at.form_id, at.base);
            if at.enable_parent == 0 {
                break;
            }
            by_script |= self.script_toggled.refs.contains(&at.enable_parent);
            flip ^= at.enable_opposite;
            match all.iter().find(|q| q.form_id == at.enable_parent) {
                Some(q) => at = *q,
                // One of another cell: taken as shown.
                None => return (by_script, flip),
            }
        }
        (by_script, at.initially_disabled() ^ flip)
    }

    /// An interior's light: its own (XCLL) under its lighting template (LTMP, LNAM). 204 of the
    /// base game's 388 rooms take a different ambient or directional light from their template.
    pub fn room_light(&self, cell: &nvv_esm::Cell, scene: &nvv_esm::SceneCell) -> std::io::Result<Option<nvv_esm::typed::CellLighting>> {
        let Some(own) = scene.info.lighting else { return Ok(None) };
        let rec = self.store.read(&cell.record)?;
        let Some((id, flags)) = nvv_esm::typed::cell_template(&rec, &self.store.remapper(rec.plugin)) else { return Ok(Some(own)) };
        Ok(Some(match self.store.get(id)?.and_then(|r| nvv_esm::typed::light_template(&r)) {
            Some(t) => own.under(&t, flags),
            None => own,
        }))
    }

    /// Bakes what the regions show from far off (`nvv_cooked::imposters`): how many files, of how
    /// many references.
    pub fn cook_imposters(&mut self) -> std::io::Result<(usize, usize)> {
        use nvv_cooked::imposters::{self, Area, SQUARE};
        use std::collections::BTreeMap;
        let mut ids: Vec<u32> = self.store.of_type(b"REGN").map(|l| l.form_id).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut regions = Vec::new();
        for id in ids {
            let Some(r) = self.store.get(id)? else { continue };
            regions.extend(nvv_esm::typed::region_imposters(&r, &self.store.remapper(r.plugin)).filter(|r| !r.1.is_empty()));
        }
        // By what shows them: those the same regions show, a file a square.
        let mut listed: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (k, r) in regions.iter().enumerate() {
            for id in &r.2 {
                let by = listed.entry(*id).or_default();
                if !by.contains(&k) {
                    by.push(k);
                }
            }
        }
        let mut files: BTreeMap<(Vec<usize>, i32, i32), Vec<Placement>> = BTreeMap::new();
        let mut own = vec![Vec::new(); regions.len()];
        for (id, by) in listed {
            let Some(r) = self.store.get(id)? else { continue };
            let Some(p) = nvv_esm::typed::placement(&r, &self.store.remapper(r.plugin)).filter(|p| p.imposter && !p.deleted()) else { continue };
            if self.is_toggled(&p) || self.animated.contains(&id) {
                by.iter().for_each(|k| own[*k].push(id));
                continue;
            }
            files.entry((by, (p.pos[0] / SQUARE).floor() as i32, (p.pos[1] / SQUARE).floor() as i32)).or_default().push(p);
        }
        let mut shows = vec![Vec::new(); regions.len()];
        let (mut n, dir) = (0, self.out.join("interiors"));
        std::fs::create_dir_all(&dir)?;
        self.imposters = true;
        let mut made = 0;
        for ((by, x, y), refs) in files {
            let low = refs.iter().map(|p| p.pos[2]).fold(f32::MAX, f32::min).round();
            let origin = [(x as f32 + 0.5) * SQUARE, (y as f32 + 0.5) * SQUARE, low];
            let baked = self.bake(0, (0, 0), origin, None, &refs, 0, None);
            if baked.batches.is_empty() {
                continue;
            }
            let id = refs[0].form_id;
            write_file(&dir.join(nvv_cooked::interiors::file_name(id)), &baked.to_packed()?)?;
            by.iter().for_each(|k| shows[*k].push(id));
            (made, n) = (made + 1, n + refs.len());
        }
        self.imposters = false;
        let areas: Vec<Area> = regions.into_iter().zip(shows.into_iter().zip(own)).filter(|(_, (s, o))| !s.is_empty() || !o.is_empty())
            .flat_map(|((world, areas, _), (shows, own))| areas.into_iter().map(move |corners| Area { world, shows: shows.clone(), own: own.clone(), corners })).collect();
        over::write_anew(&self.out.join(imposters::FILE), imposters::write(&areas).as_bytes())?;
        Ok((made, n))
    }

    /// Whether a cell cooked before imposters and bare figures were known shows either.
    pub fn stands_wrong(&mut self, p: &Placement) -> bool {
        if p.imposter {
            return true;
        }
        let Some(path) = self.store.model_of(p.base).ok().flatten().filter(|p| p.ends_with(".nif")) else { return false };
        if let Some(b) = self.bare.get(&path) {
            return *b;
        }
        let b = self.vfs.read(&path).is_some_and(|d| nvv_mesh::has_bare(&d, &self.schema));
        self.bare.insert(path, b);
        b
    }

    /// Bakes interior `id` (its geometry with its lights baked in, `interiors/<id>.nvc`)
    /// and returns its entry for `interiors.txt`.
    pub fn bake_interior(&mut self, id: u32, cell: &nvv_esm::Cell, scene: &nvv_esm::SceneCell, stats: &mut InteriorStats) -> std::io::Result<nvv_cooked::interiors::Interior> {
        use nvv_cooked::interiors::Interior;
        // Geometry around the middle of what the cell holds.
        let shown: Vec<Placement> = scene.placements.iter().filter(|p| !p.initially_disabled()).copied().collect();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &shown {
            for k in 0..3 {
                lo[k] = lo[k].min(p.pos[k]);
                hi[k] = hi[k].max(p.pos[k]);
            }
        }
        let origin = if shown.is_empty() { [0.0; 3] } else { std::array::from_fn(|k| ((lo[k] + hi[k]) * 0.5).round()) };
        let l = self.room_light(cell, scene)?;
        let rec = self.store.read(&cell.record)?;
        let grade = nvv_esm::sky::cell_image_space(&rec, &self.store.remapper(rec.plugin))
            .and_then(|id| self.store.get(id).ok().flatten())
            .and_then(|r| nvv_esm::sky::image_space(&r))
            .map(|g| to_grade(&g, nvv_cooked::sky::DAY));
        let mut bake = LightBake {
            ambient: l.map_or([60, 60, 60], |l| l.ambient).map(|v| v as f32 / 255.0),
            directional: l.map_or([80, 80, 80], |l| l.directional).map(|v| v as f32 / 255.0),
            dir: interior_light_dir(l.map_or(0, |l| l.directional_rotation_xy), l.map_or(0, |l| l.directional_rotation_z)),
            lights: Vec::new(),
        };
        for p in &scene.placements {
            let Some(li) = self.store.get(p.base)?.and_then(|r| nvv_esm::typed::light(&r)) else { continue };
            let radius = li.placed_radius(p.radius);
            if !li.shines() || radius <= 0.0 || self.lamp_switch(p, &scene.placements) != (false, false) {
                continue;
            }
            let k = li.fade.max(0.0) / 255.0;
            bake.lights.push((p.pos, radius, li.color.map(|c| c as f32 * k)));
        }
        stats.lights += bake.lights.len();
        let to = self.out.join("interiors").join(nvv_cooked::interiors::file_name(id));
        if !self.unchanged(&to, cell, None, &scene.placements) {
            let before = self.stats.out_of_range_instances;
            let cooked = self.bake_lit(0, (0, 0), origin, None, &shown, Some(&bake), 0, None);
            stats.out_of_range += self.stats.out_of_range_instances - before;
            self.note_lying(&to, &cooked, true);
            let bytes = cooked.to_packed()?;
            stats.bytes += bytes.len();
            std::fs::write(&to, bytes)?;
        }
        Ok(Interior {
            cell: id,
            name: scene.info.edid.clone().unwrap_or_default().replace(' ', "_"),
            ambient: l.map_or([60, 60, 60], |l| l.ambient),
            directional: l.map_or([80, 80, 80], |l| l.directional),
            fog: l.map_or([0, 0, 0], |l| l.fog),
            fog_near: l.map_or(0.0, |l| l.fog_near),
            fog_far: l.map_or(0.0, |l| l.fog_far),
            fog_power: l.map_or(1.0, |l| l.fog_power),
            rotation_xy: l.map_or(0, |l| l.directional_rotation_xy),
            rotation_z: l.map_or(0, |l| l.directional_rotation_z),
            baked: true,
            grade,
            full: rec.find(b"FULL").map(|d| nvv_cooked::text::decode_z(&d)).unwrap_or_default().trim().to_string(),
        })
    }

    /// The interiors reached through doors from the exterior cells of `worlds` that are
    /// `standing` (cooked, or to be), in the order met and at most `limit`, and every door
    /// between two of those places.
    fn walk_doors(&self, worlds: &[u32], limit: usize, standing: impl Fn(u32, (i32, i32)) -> bool) -> std::io::Result<(Vec<u32>, nvv_cooked::interiors::InteriorData)> {
        use nvv_cooked::interiors::{Door, InteriorData, Place};
        // Destination door → where it stands.
        let places = self.ref_places()?;
        let mut data = InteriorData::default();
        let mut queue: std::collections::VecDeque<u32> = Default::default();
        let mut seen: std::collections::HashSet<u32> = Default::default();
        let to_place = |dest: u32| places.get(&dest).copied();

        // Exterior doors in cooked cells.
        for &world in worlds {
            for (p, dest, dest_pos, dest_rot_z) in self.doors_of(Place::Exterior(world))? {
                let g = ((p.pos[0] / 4096.0).floor() as i32, (p.pos[1] / 4096.0).floor() as i32);
                if !standing(world, g) {
                    continue;
                }
                let Some(to) = to_place(dest) else { continue };
                if let Place::Interior(cell) = to {
                    if seen.insert(cell) {
                        queue.push_back(cell);
                    }
                }
                data.doors.push(Door { form_id: p.form_id, at: Place::Exterior(world), pos: p.pos, to, dest_pos, dest_rot_z });
            }
        }

        // After those with doors: where only scripts lead.
        queue.extend(self.script_interiors()?.into_iter().filter(|c| seen.insert(*c)));
        // The test rooms the dev scripts use (`nvv_cooked::interiors::TEST_INTERIORS`).
        queue.extend(nvv_cooked::interiors::TEST_INTERIORS.into_iter().filter(|c| seen.insert(*c)));

        let mut walked: Vec<u32> = Vec::new();
        while let Some(id) = queue.pop_front() {
            if walked.len() >= limit {
                break;
            }
            if self.store.cell(id).is_none() {
                continue;
            }
            // Doors out of this interior.
            for (p, dest, dest_pos, dest_rot_z) in self.doors_of(Place::Interior(id))? {
                let Some(to) = to_place(dest) else { continue };
                if let Place::Interior(next) = to {
                    if seen.insert(next) {
                        queue.push_back(next);
                    }
                }
                data.doors.push(Door { form_id: p.form_id, at: Place::Interior(id), pos: p.pos, to, dest_pos, dest_rot_z });
            }
            walked.push(id);
        }
        let reached: std::collections::HashSet<u32> = walked.iter().copied().collect();
        let ok = |p: &Place| match p {
            Place::Exterior(w) => worlds.contains(w),
            Place::Interior(c) => reached.contains(c),
        };
        data.doors.retain(|d| ok(&d.at) && ok(&d.to));
        Ok((walked, data))
    }

    /// Lists what the cook will hold before any of it is baked (`worlds.txt`,
    /// `interiors/interiors.txt` with nothing but the cells' numbers), so that the steps
    /// deciding which references are drawn on their own (`nvv-actors --objects`,
    /// `--destruct`) run first and each cell is baked once. The bake writes both anew.
    pub fn survey(&mut self, world: u32, dlc: bool, limit: usize) -> std::io::Result<(usize, usize)> {
        let found = self.reachable_worlds(world, dlc)?;
        let mut worlds = vec![world];
        worlds.extend(&found);
        let infos: Vec<_> = worlds.iter().map(|&w| self.world_info(w)).collect();
        std::fs::write(self.out.join(nvv_cooked::worlds::FILE), nvv_cooked::worlds::write(&infos))?;
        let mut cells: std::collections::HashSet<(u32, (i32, i32))> = Default::default();
        for &w in &found {
            cells.extend(self.world_cells(w)?.into_iter().map(|g| (w, g)));
        }
        let (walked, mut data) = self.walk_doors(&worlds, limit, |w, g| if w == world { self.store.exterior_cell(w, g.0, g.1).is_some() } else { cells.contains(&(w, g)) })?;
        data.interiors = walked.iter().map(|&cell| nvv_cooked::interiors::Interior { cell, name: "-".into(), ..Default::default() }).collect();
        std::fs::create_dir_all(self.out.join("interiors"))?;
        over::write_anew(&self.out.join("interiors").join("interiors.txt"), data.write().as_bytes())?;
        Ok((found.len(), walked.len()))
    }

    /// Cooks the interiors reached through doors from the cooked exterior cells of `worlds`
    /// (the first the Mojave, the others those its doors lead to), following doors between
    /// interiors and worldspaces, at most `limit` cells: `interiors/<FormID>.nvc` and
    /// `interiors/interiors.txt` (`nvv_cooked::interiors`). A door whose destination is in no
    /// cooked place is left out.
    pub fn cook_interiors(&mut self, worlds: &[u32], limit: usize) -> std::io::Result<InteriorStats> {
        let mut stats = InteriorStats::default();
        // The doors are followed first (the interiors' order is the walk's), then baked many
        // at once.
        let (walked, mut data) = self.walk_doors(worlds, limit, |w, g| nvv_cooked::worldpak::size(&self.out, &nvv_cooked::cell_path(&self.out, nvv_cooked::EXTERIOR_DIR, w, g)).is_some())?;
        std::fs::create_dir_all(self.out.join("interiors"))?;
        let baked = self.fan_out(&walked, |c, &id| {
            let cell = c.store.cell(id).expect("walked above");
            let scene = c.store.load_scene_cell(cell)?;
            let mut stats = InteriorStats::default();
            let interior = c.bake_interior(id, cell, &scene, &mut stats)?;
            Ok((interior, stats))
        })?;
        for (interior, s) in baked {
            data.interiors.push(interior);
            stats.add(&s);
        }
        stats.interiors = data.interiors.len();
        stats.doors = data.doors.len();
        over::write_anew(&self.out.join("interiors").join("interiors.txt"), data.write().as_bytes())?;
        Ok(stats)
    }
}

/// The player's sounds (`cooked/sound/<name>.wav`) and the game files they come from: the
/// 9mm pistol's first-person shot and a bullet hitting flesh [observed: Fallout - Sound.bsa;
/// decision: one weapon until the player has an inventory].
pub const PLAYER_SOUNDS: [(&str, &str); 52] = [
    ("gun_fire_1", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_01.wav"),
    ("gun_fire_2", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_02.wav"),
    ("gun_fire_3", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_03.wav"),
    ("gun_fire_4", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_04.wav"),
    ("impact_flesh_1", "sound\\fx\\fx\\bullet\\impact\\flesh\\fx_bullet_impact_flesh_06.wav"),
    ("impact_flesh_2", "sound\\fx\\fx\\bullet\\impact\\flesh\\fx_bullet_impact_flesh_07.wav"),
    ("impact_flesh_3", "sound\\fx\\fx\\bullet\\impact\\flesh\\fx_bullet_impact_flesh_08.wav"),
    // A thrown grenade striking the ground or a wall as it bounces [observed: Fallout -
    // Sound.bsa, sound\fx\phy\weapon\grenade].
    ("grenade_bounce_1", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_01.wav"),
    ("grenade_bounce_2", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_02.wav"),
    ("grenade_bounce_3", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_03.wav"),
    ("grenade_bounce_4", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_04.wav"),
    ("grenade_bounce_5", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_05.wav"),
    ("grenade_bounce_6", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_06.wav"),
    // The lock's sounds [observed: Fallout - Sound.bsa, sound\fx\ui\lockpicking\<kind>].
    ("lockpick_break_1", "sound\\fx\\ui\\lockpicking\\pickbreak\\ui_lockpicking_pickbreak_01.wav"),
    ("lockpick_break_2", "sound\\fx\\ui\\lockpicking\\pickbreak\\ui_lockpicking_pickbreak_02.wav"),
    ("lockpick_break_3", "sound\\fx\\ui\\lockpicking\\pickbreak\\ui_lockpicking_pickbreak_03.wav"),
    ("lockpick_move_1", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_01.wav"),
    ("lockpick_move_2", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_02.wav"),
    ("lockpick_move_3", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_03.wav"),
    ("lockpick_move_4", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_04.wav"),
    ("lockpick_tension_1", "sound\\fx\\ui\\lockpicking\\picktension\\ui_lockpicking_picktension_01_lpm.wav"),
    ("lockpick_turn_1", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_01.wav"),
    ("lockpick_turn_2", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_02.wav"),
    ("lockpick_turn_3", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_03.wav"),
    ("lockpick_turn_4", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_04.wav"),
    ("lockpick_stop_1", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_01.wav"),
    ("lockpick_stop_2", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_02.wav"),
    ("lockpick_stop_3", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_03.wav"),
    ("lockpick_stop_4", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_04.wav"),
    ("lockpick_unlock_1", "sound\\fx\\ui\\lockpicking\\unlock\\ui_lockpicking_unlock.wav"),
    // The hacking game's [observed: sound\fx\ui\hacking, its char\single and char\enter].
    ("hack_char_1", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_01.wav"),
    ("hack_char_2", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_02.wav"),
    ("hack_char_3", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_03.wav"),
    ("hack_char_4", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_04.wav"),
    ("hack_enter_1", "sound\\fx\\ui\\hacking\\char\\enter\\ui_hacking_charenter_01.wav"),
    ("hack_enter_2", "sound\\fx\\ui\\hacking\\char\\enter\\ui_hacking_charenter_02.wav"),
    ("hack_enter_3", "sound\\fx\\ui\\hacking\\char\\enter\\ui_hacking_charenter_03.wav"),
    ("hack_good_1", "sound\\fx\\ui\\hacking\\ui_hacking_passgood.wav"),
    ("hack_bad_1", "sound\\fx\\ui\\hacking\\ui_hacking_passbad.wav"),
    // V.A.T.S.'s own sounds (the game's UI sounds for it).
    ("vats_enter_1", "sound\\fx\\ui\\vats\\ui_vats_enter.wav"),
    ("vats_ready_1", "sound\\fx\\ui\\vats\\ui_vats_ready.wav"),
    ("vats_part_1", "sound\\fx\\ui\\vats\\ui_vats_selecttargetpart.wav"),
    ("vats_target_1", "sound\\fx\\ui\\vats\\ui_vats_selecttarget.wav"),
    ("vats_move_1", "sound\\fx\\ui\\vats\\ui_vats_move.wav"),
    ("vats_cancel_1", "sound\\fx\\ui\\vats\\ui_vats_cancel.wav"),
    ("vats_exit_1", "sound\\fx\\ui\\vats\\ui_vats_exit.wav"),
    ("vats_camera_in_1", "sound\\fx\\ui\\vats\\ui_vats_camera_in.wav"),
    ("vats_camera_out_1", "sound\\fx\\ui\\vats\\ui_vats_camera_out.wav"),
    // The menus' sounds: UIMenuFocus as the choice moves, UIMenuOK as one is taken,
    // UIMenuCancel going back, UIMenuPrevNext for arrows [observed: list_box_template.xml
    // `mouseoversound`/`clicksound`, start_menu.xml; NVForever audio.md].
    ("menu_focus_1", "sound\\fx\\ui\\menu\\ui_menu_focus.wav"),
    ("menu_ok_1", "sound\\fx\\ui\\menu\\ui_menu_ok.wav"),
    ("menu_cancel_1", "sound\\fx\\ui\\menu\\ui_menu_cancel.wav"),
    ("menu_prevnext_1", "sound\\fx\\ui\\menu\\ui_menu_prevnext.wav"),
];

impl<'a> Cooker<'a> {
    /// Copies [`PLAYER_SOUNDS`] to `sound/`; returns how many were found.
    pub fn cook_player_sounds(&mut self) -> std::io::Result<usize> {
        let dir = self.out.join("sound");
        std::fs::create_dir_all(&dir)?;
        let mut n = 0;
        for (name, path) in PLAYER_SOUNDS {
            if let Some(bytes) = self.vfs.read(path) {
                std::fs::write(dir.join(format!("{name}.wav")), bytes)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

impl<'a> Cooker<'a> {
    /// Writes `map/`: the worldspace's map picture (WRLD `ICON`, under `textures\`) as
    /// `worldmap.dds` (all its mips) and `map.txt`: `usable <width> <height>` and
    /// `cells <NW x> <NW y> <SE x> <SE y>` from `MNAM` (usable picture size in pixels, the
    /// cells at its corners [documented: xEdit WRLD MNAM]). Returns the picture's path.
    pub fn cook_map(&mut self, world: u32) -> std::io::Result<String> {
        let w = self.store.get(world)?.ok_or_else(|| std::io::Error::other("no worldspace"))?;
        let icon = w.find(b"ICON").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>()).ok_or_else(|| std::io::Error::other("no ICON"))?;
        let mnam = w.find(b"MNAM").ok_or_else(|| std::io::Error::other("no MNAM"))?;
        if mnam.len() < 16 {
            return Err(std::io::Error::other("short MNAM"));
        }
        let i32_at = |o: usize| i32::from_le_bytes([mnam[o], mnam[o + 1], mnam[o + 2], mnam[o + 3]]);
        let i16_at = |o: usize| i16::from_le_bytes([mnam[o], mnam[o + 1]]);
        let path = format!("textures\\{}", icon.to_ascii_lowercase().replace('/', "\\").trim_start_matches("textures\\"));
        let bytes = self.vfs.read(&path).ok_or_else(|| std::io::Error::other(format!("missing {path}")))?;
        let dir = self.out.join("map");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("worldmap.dds"), &bytes)?;
        std::fs::write(dir.join("map.txt"), format!("usable {} {}\ncells {} {} {} {}\n", i32_at(0), i32_at(4), i16_at(8), i16_at(10), i16_at(12), i16_at(14)))?;
        Ok(format!("{path} ({} bytes), usable {}x{}, cells NW ({}, {}) SE ({}, {})", bytes.len(), i32_at(0), i32_at(4), i16_at(8), i16_at(10), i16_at(12), i16_at(14)))
    }

    /// Writes `places.txt`: the worldspace's map markers (persistent references with XMRK and a
    /// FULL name [documented: xEdit REFR]), one `x y z name` line each, sorted by name.
    pub fn cook_places(&mut self, world: u32) -> std::io::Result<usize> {
        let mut places = Vec::new();
        for c in self.store.persistent_cells(world).collect::<Vec<_>>() {
            for r in self.store.load_cell(c)?.records {
                if r.find(b"XMRK").is_none() {
                    continue;
                }
                let Some(name) = r.find(b"FULL").map(|d| nvv_cooked::text::decode_z(&d)) else { continue };
                let Some(p) = nvv_esm::typed::placement(&r, &self.store.remapper(r.plugin)).filter(|p| !p.deleted()) else { continue };
                if !name.trim().is_empty() {
                    places.push((name.trim().to_string(), p.pos, marker_type(&r)));
                }
            }
        }
        places.sort_by(|a, b| a.0.cmp(&b.0));
        let mut text = String::new();
        let mut types = String::new();
        for (name, p, t) in &places {
            text += &format!("{:.0} {:.0} {:.0} {}\n", p[0], p[1], p[2], name);
            types += &format!("{:.0} {:.0} {t}\n", p[0], p[1]);
        }
        std::fs::write(self.out.join("places.txt"), text)?;
        // Each marker's type (its icon on the Pip-Boy's map): `x y type`.
        std::fs::write(self.out.join(MARKER_TYPES_FILE), types)?;
        Ok(places.len())
    }
}

/// The map markers' types, `x y type` (the Mojave's, then the other worldspaces').
pub const MARKER_TYPES_FILE: &str = "places_types.txt";

/// A map marker's type (`TNAM`'s first byte: 0 None, 1 City … 14 Vault [documented: xEdit
/// REFR map marker data; NVForever pipboy.md §5.3]).
fn marker_type(r: &nvv_esm::RecordData) -> u8 {
    r.find(b"TNAM").and_then(|d| d.first().copied()).unwrap_or(0)
}

/// GMSTs the interface shows (the install's own language).
pub const UI_STRINGS: [&str; 53] = [
    "sTargetTypeOpenDoor",
    "sTargetTypeTalk",
    "sTargetTypeTake",
    "sSearch",
    "sTargetTypeActivate",
    "sTargetTypeOpen",
    // The Sleep / Wait menu (NVForever wait-menu.md §3, §9): the two refusals have records
    // in FalloutNV.esm [observed there]; the others are in the executable, so their
    // defaults below are the port's own words.
    "sNoWaitHostilActorsNear",
    "sNoSleepHostileActorsNear",
    "sNoSleepInOwnedBed",
    "sWait",
    "sSleep",
    "sCancel",
    "sHowManyWait",
    // The container, barter, message and quantity menus (NVForever barter-menu.md §3, §7,
    // menu-xml.md §2.4): in the executable for the English game, so the defaults are the
    // words the original's screenshots show.
    "sTakeAll",
    "sAccept",
    "sExit",
    "sOk",
    "sHowMany",
    "sInventoryCaps",
    "sInventoryWeight",
    "sInventoryItems",
    // The recipe menu (NVForever crafting.md §3): its list's title and the words over
    // where a recipe is made, its skill and its ingredients.
    "sRecipes",
    "sMadeAt",
    "sSkillRequirement",
    "sIngredients",
    // The prompts under the crosshair, a lock's levels, an item's figures, and the race
    // menu's words.
    "sSteal",
    "sLocked",
    "sTargetTypeSit",
    "sTargetTypeSleep",
    "sDisarmMine",
    "sLockLevelNameVeryEasy",
    "sLockLevelNameEasy",
    "sLockLevelNameAverage",
    "sLockLevelNameHard",
    "sLockLevelNameVeryHard",
    "sLockLevelNameImpossible",
    "sInventoryWeightUpper",
    "sInventoryValue",
    "sSexMale",
    "sSexFemale",
    "sRace",
    "sFace",
    "sHair",
    "sEyes",
    "sShape",
    "sTone",
    "sAge",
    "sDone",
    "sBack",
    "sNext",
    "sRandom",
    "sReset",
    "sName",
];

/// The same strings' built-in values, used when no plugin has the GMST: the English game keeps
/// its interface defaults in the executable and only translated installs override them in
/// the master [observed: the English FalloutNV.esm has none of these six GMSTs, the Spanish
/// one had all of them].
/// The race menu's words, GMSTs and what stands for one that only the executable has (the
/// English game's; the port's own words) [the settings RaceSexMenu::_Create 0x007acb60 and
/// AddFaceSliders 0x007afaf0 read].
pub const RACE_STRINGS: [(&str, &str); 76] = [
    // The wait menu, lock picking, the Pip-Boy and repairs.
    ("sHour", "hour"),
    ("sHours", "hours"),
    ("sForceLock", "Force Lock"),
    ("sLockpickSkillText", "Lockpick"),
    ("sStatsCrippled", "Crippled"),
    ("sStatsNoEffects", "No Effects"),
    ("sRepairServicesTitle", "REPAIR"),
    ("sRepairSkill", "Repair skill"),
    ("sMale", "Male"),
    ("sFemale", "Female"),
    ("sBald", "Bald"),
    ("sYes", "Yes"),
    ("sNo", "No"),
    ("sRSMSex", "Sex"),
    ("sRSMRace", "Race"),
    ("sRSMFace", "Face"),
    ("sRSMHair", "Hair"),
    ("sRSMPreset", "Preset:"),
    ("sRSMCustom", "Custom"),
    ("sRSMCustomize", "Customize"),
    ("sRSMRandomize", "Randomize"),
    ("sRSMAge", "Age"),
    ("sRSMHairStyle", "Hair Style"),
    ("sRSMHairColor", "Hair Color"),
    ("sRSMFacialHair", "Facial Hair"),
    ("sRSMEyeColor", "Eye Color"),
    ("sRSMEyeSockets", "Eye Sockets"),
    ("sRSMGeneral", "General"),
    ("sRSMConfirmDone", "Are you happy with"),
    ("sRSMCharacter", "this character"),
    ("sRSMRedAbbrev", "R"),
    ("sRSMGreenAbbrev", "G"),
    ("sRSMBlueAbbrev", "B"),
    ("sForehead", "Forehead"),
    ("sBrow", "Brow"),
    ("sNose", "Nose"),
    ("sMouth", "Mouth"),
    ("sCheeks", "Cheeks"),
    ("sJaw", "Jaw"),
    ("sChin", "Chin"),
    ("sBeard", "Beard"),
    ("sEyebrows", "Eyebrows"),
    ("sEyeliner", "Eyeliner"),
    ("sLips", "Lips"),
    ("sRSMShapeOption01", "Higher/Lower"),
    ("sRSMShapeOption02", "Inner Up/Down"),
    ("sRSMShapeOption03", "Outer Up/Down"),
    ("sRSMShapeOption04", "Lower/Higher"),
    ("sRSMShapeOption05", "Flat/Pronounced"),
    ("sRSMShapeOption06", "Thin/Wide"),
    ("sRSMShapeOption07", "Concave/Convex"),
    ("sRSMShapeOption09", "Forward/Back"),
    ("sRSMShapeOption10", "Out/In"),
    ("sRSMShapeOption11", "Retracted/Jutting"),
    ("sRSMShapeOption12", "Shallow/Deep"),
    ("sRSMShapeOption13", "Small/Large"),
    ("sRSMShapeOption14", "Tall/Short"),
    ("sRSMShapeOption15", "Wide/Thin"),
    ("sRSMShapeOption16", "Down/Up"),
    ("sRSMShapeOption19", "Together/Apart"),
    ("sRSMShapeOption22", "Heavy/Light"),
    ("sRSMShapeOption27", "Tilt Forward/Back"),
    ("sRSMShapeOption30", "Slope High/Low"),
    ("sRSMShapeOption36", "Large/Small"),
    ("sRSMShapeOption40", "Underbite/Overbite"),
    ("sRSMShapeOption42", "Bridge Depth"),
    ("sRSMShapeOption45", "Flat/Pointed"),
    ("sRSMShapeOption46", "Nostril Tilt"),
    ("sRSMShapeOption48", "Nostrils Wide/Thin"),
    ("sRSMShapeOption50", "Sellion Height"),
    ("sRSMShapeOption54", "Short/Long"),
    ("sRSMToneOption01", "Brightness"),
    ("sRSMToneOption06", "Moustache"),
    ("sRSMToneOption24", "Shade"),
    ("sRSMToneOption25", "Blue Tint"),
    ("sRSMToneOption26", "Yellow Tint"),
];

pub const UI_DEFAULTS: [&str; 53] = [
    "Open",
    "Talk",
    "Take",
    "Search",
    "Activate",
    "Open",
    "Enemies are near: no waiting now.",
    "Enemies are near: no sleeping now.",
    "This bed is someone else's.",
    "Wait",
    "Sleep",
    "Cancel",
    "Hours to pass",
    "Take All",
    "Accept",
    "Exit",
    "OK",
    "How many?",
    "Caps",
    "Wg",
    "Items",
    "Recipes",
    "Made At",
    "Skill",
    "Ingredients",
    "Steal",
    "Locked",
    "Sit",
    "Sleep",
    "Disarm",
    "Very Easy",
    "Easy",
    "Average",
    "Hard",
    "Very Hard",
    "Requires Key",
    "WG",
    "VAL",
    "Male",
    "Female",
    "Race",
    "Face",
    "Hair",
    "Eyes",
    "Shape",
    "Tone",
    "Age",
    "Done",
    "Back",
    "Next",
    "Random",
    "Reset",
    "Name",
];

/// The fonts `Fallout_default.ini` names in the original game, for a copy whose own list is
/// missing or names files that are not there.
const ORIGINAL_FONTS: &[(u32, &str)] = &[
    (1, "glow_monofonto_large"),
    (2, "monofonto_large"),
    (3, "glow_monofonto_medium"),
    (4, "monofonto_verylarge02_dialogs2"),
    (5, "fixedsys_comp_uniform_width"),
    (6, "glow_monofonto_vl_dialogs"),
    (7, "baked-in_monofonto_large"),
    (8, "glow_futura_caps_large"),
    (9, "nvfont_test"),
];

impl<'a> Cooker<'a> {
    /// A font and its picture: the one the font file itself names [NVForever fonts.md §2.2:
    /// a translation's may be called otherwise than the font], else the one called after it.
    fn font_files(&mut self, fnt: &str) -> Option<(Vec<u8>, Vec<u8>)> {
        let fnt = fnt.trim().to_ascii_lowercase().replace('/', "\\");
        let bytes = self.vfs.read(&fnt)?;
        let named = fnv_font::Font::parse(&bytes).ok()?.tex_path();
        let guessed = fnt.trim_end_matches(".fnt").to_string() + "_0_lod_a.tex";
        let tex = [named, guessed].into_iter().find_map(|t| self.vfs.read(&t).filter(|b| fnv_font::Tex::parse(b).is_ok()))?;
        Some((bytes, tex))
    }

    /// Writes `ui/`: the nine interface fonts (`font<n>.fnt` and its `.tex` picture, as the
    /// game's `Fallout_default.ini` `sFontFile_<n>` names them) and `strings.txt` (`key=value`:
    /// the GMSTs of [`UI_STRINGS`] and `world` = the worldspace's FULL name).
    pub fn cook_ui(&mut self, world: u32, font_files: &[(u32, String)]) -> std::io::Result<usize> {
        let dir = self.out.join("ui");
        std::fs::create_dir_all(dir.join("fonts"))?;
        let mut fonts = 0;
        // The copy's own font, else the original game's: a menu whose font is missing shows
        // no text at all (the port issue 11, a Polish copy's empty Pip-Boy).
        let numbers: std::collections::BTreeSet<u32> = font_files.iter().map(|(n, _)| *n).chain(ORIGINAL_FONTS.iter().map(|(n, _)| *n)).collect();
        for n in numbers {
            let own = font_files.iter().rev().find(|(k, _)| *k == n).map(|(_, f)| f.clone());
            let original = ORIGINAL_FONTS.iter().find(|(k, _)| *k == n).map(|(_, f)| format!("textures\\fonts\\{f}.fnt"));
            let found = own.into_iter().chain(original).find_map(|f| self.font_files(&f));
            let Some((bytes, tex_bytes)) = found else {
                println!("  ui: font {n} is not in this copy of the game (its file or its picture)");
                continue;
            };
            std::fs::write(dir.join("fonts").join(format!("font{n}.fnt")), bytes)?;
            std::fs::write(dir.join("fonts").join(format!("font{n}.tex")), tex_bytes)?;
            fonts += 1;
        }
        // In the cook's code page (a translation's GMSTs and names).
        let text_of = |d: Vec<u8>| nvv_cooked::text::decode_z(&d);
        let mut found: HashMap<String, String> = HashMap::new();
        for loc in self.store.of_type(b"GMST").collect::<Vec<_>>() {
            let Ok(r) = self.store.read(&loc) else { continue };
            let Some(ed) = r.edid() else { continue };
            if UI_STRINGS.contains(&ed.as_str()) || RACE_STRINGS.iter().any(|(k, _)| *k == ed) || nvv_cooked::words::WORDS.iter().any(|(_, k)| *k == ed) {
                if let Some(v) = r.find(b"DATA") {
                    found.insert(ed, text_of(v));
                }
            }
        }
        let mut lines = String::new();
        for (key, default) in UI_STRINGS.iter().zip(UI_DEFAULTS) {
            lines += &format!("{key}={}\n", found.get(*key).map_or(default, |v| v.as_str()));
        }
        // Only what this copy has: the English word stands where a setting is missing.
        for (_, key) in nvv_cooked::words::WORDS {
            if let Some(v) = found.get(key).filter(|_| !UI_STRINGS.contains(&key) && !RACE_STRINGS.iter().any(|(k, _)| *k == key)) {
                lines += &format!("{key}={v}\n");
            }
        }
        for (key, default) in RACE_STRINGS {
            lines += &format!("{key}={}\n", found.get(key).map_or(default, |v| v.as_str()));
        }
        if let Some(w) = self.store.get(world)? {
            if let Some(full) = w.find(b"FULL") {
                lines += &format!("world={}\n", text_of(full));
            }
        }
        std::fs::write(dir.join("strings.txt"), lines)?;
        Ok(fonts)
    }
}

/// The grade of time of day `time`, with the sun's strength against the Mojave's clear
/// weather then, whose light the renderer's colours are taken for [NVForever
/// `fnv_world::imagespace::REFERENCE_DIMMER` and `sun_scale`, world.md §6 "Sunlight Dimmer"].
fn to_grade(g: &nvv_esm::sky::Grade, time: usize) -> nvv_cooked::sky::Grade {
    /// Sunrise, day, sunset, night, high noon, midnight.
    const REFERENCE: [f32; nvv_cooked::sky::TIMES] = [1.65, 1.21, 1.3, 1.1, 1.21, 1.1];
    nvv_cooked::sky::Grade {
        saturation: g.saturation,
        contrast_avg_lum: g.contrast_avg_lum,
        contrast: g.contrast,
        brightness: g.brightness,
        tint: g.tint,
        tint_amount: g.tint_amount,
        sky: if g.lum_ramp.is_finite() { g.lum_ramp.clamp(0.0, 8.0) } else { 1.0 },
        sun: if g.sun_dimmer.is_finite() { (g.sun_dimmer / REFERENCE[time]).clamp(0.0, 8.0) } else { 1.0 },
    }
}

/// A reference's transform: rotation (row-major, rotates column vectors) · scale, then translation.
struct Xform {
    r: [[f32; 3]; 3],
    s: f32,
    t: [f32; 3],
}

impl Xform {
    fn of(p: &Placement) -> Xform {
        Xform { r: p.rotation(), s: p.scale, t: p.pos }
    }
    fn point(&self, v: [f32; 3]) -> [f32; 3] {
        let r = &self.r;
        let v = [v[0] * self.s, v[1] * self.s, v[2] * self.s];
        [
            self.t[0] + r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
            self.t[1] + r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
            self.t[2] + r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
        ]
    }
    fn normal(&self, n: [f32; 3]) -> [f32; 3] {
        let r = &self.r;
        let v = [
            r[0][0] * n[0] + r[0][1] * n[1] + r[0][2] * n[2],
            r[1][0] * n[0] + r[1][1] * n[1] + r[1][2] * n[2],
            r[2][0] * n[0] + r[2][1] * n[1] + r[2][2] * n[2],
        ];
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn vertex_of(part: &Part, i: usize, xf: &Xform, origin: [f32; 3]) -> Vertex {
    let w = xf.point(part.positions[i]);
    let n = xf.normal(part.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]));
    let uv = part.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
    let c = part.colors.get(i).copied().unwrap_or([255; 4]);
    ([w[0] - origin[0], w[1] - origin[1], w[2] - origin[2]], n, uv, c)
}

/// The landscape's textures repeat every two vertices (`nvv_mesh::terrain`).
const LAND_REPEAT: f32 = 256.0;

/// How many units of a part's surface its texture covers once: the mean over its area.
fn repeat_length(part: &Part) -> f32 {
    let (mut sum, mut all) = (0f64, 0f64);
    for t in part.indices.chunks_exact(3) {
        let at = [t[0] as usize, t[1] as usize, t[2] as usize];
        let (Some(p), Some(uv)) = (at.iter().map(|&i| part.positions.get(i)).collect::<Option<Vec<_>>>(), at.iter().map(|&i| part.uvs.get(i)).collect::<Option<Vec<_>>>()) else { continue };
        let side = |a: usize, k: usize| (p[a][k] - p[0][k]) as f64;
        let area = (0..3).map(|k| (side(1, (k + 1) % 3) * side(2, (k + 2) % 3) - side(1, (k + 2) % 3) * side(2, (k + 1) % 3)).powi(2)).sum::<f64>().sqrt();
        let flat = ((uv[1][0] - uv[0][0]) as f64 * (uv[2][1] - uv[0][1]) as f64 - (uv[1][1] - uv[0][1]) as f64 * (uv[2][0] - uv[0][0]) as f64).abs();
        if flat > 1e-7 && area.is_finite() && flat.is_finite() {
            sum += area * (area / flat).sqrt();
            all += area;
        }
    }
    if all > 0.0 { (sum / all) as f32 } else { 0.0 }
}

/// Area-weighted vertex normals for meshes stored without them (LOD terrain), facing up.
fn face_normals(pos: &[[f32; 3]], idx: &[u32]) -> Vec<[f32; 3]> {
    let mut n = vec![[0f32; 3]; pos.len()];
    for t in idx.chunks_exact(3) {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let mut f = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        if f[2] < 0.0 {
            f = [-f[0], -f[1], -f[2]]; // terrain faces up whichever way a triangle is wound
        }
        for &i in t {
            for k in 0..3 {
                n[i as usize][k] += f[k];
            }
        }
    }
    for v in &mut n {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        *v = if l > 0.0 { [v[0] / l, v[1] / l, v[2] / l] } else { [0.0, 0.0, 1.0] };
    }
    n
}


/// A reference's rotation from its stored angles (radians), row-major, `v' = M v`: as
/// `nvv_esm::typed::Placement::rotation` turns a placed reference.
fn ref_rotation(a: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = (-a[0]).sin_cos();
    let (sy, cy) = (-a[1]).sin_cos();
    let (sz, cz) = (-a[2]).sin_cos();
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
        let mut m = [[0.0f32; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, c) in row.iter_mut().enumerate() {
                *c = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        m
    };
    mul(mul(rx, ry), rz)
}

#[cfg(test)]
mod script_move_tests {
    use super::player_moves;

    #[test]
    fn where_scripts_take_the_player() {
        let text = "begin OnActivate\n\tplayer.MoveTo Lucky38BasementMarker\n; player.moveto Old\n  if x\n PlayerRef.moveto  \"B\" 0 0 10\nBobPlayer.moveto C\nVictorRef.moveto D\nplayer.movetomarker E\n";
        assert_eq!(player_moves(text), ["lucky38basementmarker", "b"]);
    }
}
