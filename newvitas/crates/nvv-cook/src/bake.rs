//! Turns placed shapes into a cooked cell's batches: what never shows is left out, equal
//! vertices become one, and every batch of objects gets ranges with fewer triangles for when
//! it is far away. The near picture is the same; the Vita's GPU reads and transforms less.

use nvv_cooked::{pack_vertex, AlphaKind, Batch, CookedCell, Tier, COLOR_AT, DISTANT_LOD_ERRORS, LAND_VERTS, LOD_ERRORS, NORMAL_AT, POS_SCALE, UV_AT, VERTEX_BYTES};
use std::collections::{HashMap, HashSet};

/// Batches are split past this many vertices.
pub const MAX_BATCH_VERTICES: usize = 16384;

/// What the shapes of one batch have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub tier: Tier,
    pub alpha: AlphaKind,
    /// Terrain layers: which one, as each is blended over those before it.
    pub layer: i16,
    pub two_sided: bool,
    /// `nvv_cooked::Batch::unlit`.
    pub unlit: bool,
    /// `nvv_cooked::Batch::emit`.
    pub emit: u16,
    pub texture: u16,
    pub alpha_ref: u8,
    /// The 1024-unit chunk of a cell, or the cell of a LOD square (`nvv_cooked::Batch::cell`).
    pub cell: u8,
    /// `nvv_cooked::Batch::uv_exp`.
    uv_exp: u8,
    /// Pieces of one look in one plane, papers strewn over papers: how many this one lies on ([`Planes`]).
    over: u8,
}

impl Key {
    pub fn new(cell: u8, texture: u16, alpha: AlphaKind, alpha_ref: u8, tier: Tier) -> Key {
        Key { tier, alpha, layer: 0, two_sided: false, unlit: false, emit: 0, texture, alpha_ref, cell, uv_exp: 0, over: 0 }
    }

    pub fn unlit(self, unlit: bool) -> Key {
        Key { unlit, ..self }
    }

    pub fn emit(self, emit: u16) -> Key {
        Key { emit, ..self }
    }

    pub fn two_sided(self, two_sided: bool) -> Key {
        Key { two_sided, ..self }
    }

    pub fn layer(self, layer: i16) -> Key {
        Key { layer, ..self }
    }

    /// The triangles of an alpha-tested look that are solid in its texture: no test for them,
    /// but the same place in the order.
    pub fn solid(self) -> Key {
        Key { alpha: AlphaKind::Opaque, alpha_ref: nvv_cooked::SOLID_CUTOUT, ..self }
    }

    /// The drawing order: by pass, then one look after the other, its batches so that those
    /// next to each other in the world mostly follow each other (and go in one draw).
    fn order(&self) -> impl Ord {
        let pass = match (self.tier, self.alpha) {
            (Tier::TerrainBase, _) => 1,
            (Tier::TerrainLayer, _) => 3,
            (_, AlphaKind::Opaque) if self.alpha_ref != nvv_cooked::SOLID_CUTOUT => 0,
            (_, AlphaKind::Opaque) => 2,
            (_, AlphaKind::Test) => 2,
            (_, AlphaKind::Blend | AlphaKind::Add | AlphaKind::Multiply) => 4,
        };
        // The 4 x 4 chunks along a Hilbert curve.
        const CURVE: [u8; 16] = [0, 1, 14, 15, 3, 2, 13, 12, 4, 7, 8, 11, 5, 6, 9, 10];
        let place = CURVE.get(self.cell as usize).copied().unwrap_or(self.cell);
        ((pass, self.layer, self.two_sided, self.unlit, self.emit, self.alpha, self.alpha_ref, self.uv_exp), (self.texture, self.tier, place, self.over))
    }
}

/// A cell's landscape, to tell what lies under it. Cell-local (the origin is its middle).
pub struct Ground<'a> {
    heights: &'a [f32],
    base: f32,
}

impl<'a> Ground<'a> {
    /// `base`: the world height of the cell's origin.
    pub fn new(heights: &'a [f32], base: f32) -> Option<Ground<'a>> {
        (heights.len() == LAND_VERTS).then_some(Ground { heights, base })
    }

    /// The drawn landscape's height (its squares are split from south-west to north-east).
    fn at(&self, x: f32, y: f32) -> Option<f32> {
        let (fx, fy) = ((x + 2048.0) / 128.0, (y + 2048.0) / 128.0);
        if !(0.0..=32.0).contains(&fx) || !(0.0..=32.0).contains(&fy) {
            return None;
        }
        let (c, r) = ((fx as usize).min(31), (fy as usize).min(31));
        let (u, v) = (fx - c as f32, fy - r as f32);
        let h = |c: usize, r: usize| self.heights[r * 33 + c] - self.base;
        let (sw, ne) = (h(c, r), h(c + 1, r + 1));
        Some(if u >= v {
            let se = h(c + 1, r);
            sw + u * (se - sw) + v * (ne - se)
        } else {
            let nw = h(c, r + 1);
            sw + v * (nw - sw) + u * (ne - nw)
        })
    }

    /// Whether a triangle lies wholly under the landscape, and at least `DEPTH` deep.
    fn buries(&self, t: [[f32; 3]; 3]) -> bool {
        const DEPTH: f32 = 8.0;
        let under = |p: [f32; 3]| self.at(p[0], p[1]).is_some_and(|h| p[2] < h - DEPTH);
        if !t.iter().all(|p| under(*p)) {
            return false;
        }
        // Between its corners, every 32 units.
        let side = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let n = (side(t[0], t[1]).max(side(t[1], t[2])).max(side(t[2], t[0])) / 32.0).ceil().max(1.0) as usize;
        (0..=n).all(|i| {
            (0..=n - i).all(|j| {
                let (a, b) = (i as f32 / n as f32, j as f32 / n as f32);
                under(std::array::from_fn(|k| t[0][k] * (1.0 - a - b) + t[1][k] * a + t[2][k] * b))
            })
        })
    }
}

/// What was left out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Saved {
    /// Triangles without an area, repeated, or under the landscape.
    pub empty: usize,
    pub repeated: usize,
    pub buried: usize,
}

/// The most pieces of one look that are told apart in one plane, over the first: what is lifted
/// further is lifted no more (`nvv_cooked::lying::MOST`).
const MOST_OVER: u8 = 3;

/// Where a batch has surface, at points [`Planes::STEP`] apart: litter, stains and floors of one look that
/// overlap in one plane flashed through one another, as nothing told one from the other within a batch.
///
/// The points lie in squares of 8 by 8, each looked up once for a row of them: with an entry and a list for
/// every point this was the larger half of the whole cook.
#[derive(Default)]
struct Planes {
    /// A square's place in `heads`, by its number.
    squares: HashMap<u64, u32, Quick>,
    /// The last point put at each place of each square.
    heads: Vec<[u32; 64]>,
    points: Vec<At>,
    normals: Vec<[f32; 3]>,
}

/// A point that is there: how high, which way it faces, the one before it at its place.
struct At {
    high: f32,
    normal: u32,
    before: u32,
}

/// A part's points.
#[derive(Default)]
struct Points {
    /// The square (axis and place in one number), the place in it, how high there, the way it faces.
    all: Vec<(u64, u8, f32, u32)>,
    normals: Vec<[f32; 3]>,
}

#[derive(Clone, Copy, Default)]
struct Quick;

struct QuickHash(u64);

impl std::hash::BuildHasher for Quick {
    type Hasher = QuickHash;
    fn build_hasher(&self) -> QuickHash {
        QuickHash(0)
    }
}

impl std::hash::Hasher for QuickHash {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(8) {
            let mut x = [0; 8];
            x[..b.len()].copy_from_slice(b);
            self.write_u64(u64::from_le_bytes(x));
        }
    }
    fn write_usize(&mut self, x: usize) {
        self.write_u64(x as u64);
    }
    fn write_u64(&mut self, x: u64) {
        let h = (self.0.rotate_left(5) ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ h >> 32;
    }
}

const NONE: u32 = u32::MAX;

impl Planes {
    const STEP: f32 = 4.0;
    /// As near as this, two surfaces are in one plane once their places are rounded.
    const NEAR: f32 = 0.26;
    /// Fewer points shared than this are an edge or a corner.
    const SHARED: usize = 6;

    /// A part's points.
    fn of(vertices: &[Vertex], indices: &[u32]) -> Points {
        let mut out = Points::default();
        for t in indices.chunks_exact(3) {
            let [Some(a), Some(b), Some(c)] = [0, 1, 2].map(|k| vertices.get(t[k] as usize)) else { continue };
            // As they are kept, in whole steps.
            let [a, b, c] = [a, b, c].map(|v| v.0.map(|x| (x / POS_SCALE).round() * POS_SCALE));
            let (e, f): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i]));
            let n = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]];
            let l = n.iter().map(|x| x * x).sum::<f32>().sqrt();
            if l < 1.0 {
                continue;
            }
            let n = n.map(|x| x / l);
            let axis = (0..3).max_by(|i, j| n[*i].abs().total_cmp(&n[*j].abs())).unwrap_or(2);
            let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
            let from = |k: usize| (a[k].min(b[k]).min(c[k]) / Self::STEP - 0.5).ceil() as i32;
            let to = |k: usize| (a[k].max(b[k]).max(c[k]) / Self::STEP - 0.5).floor() as i32;
            let normal = out.normals.len() as u32;
            out.normals.push(n);
            for iu in from(u)..=to(u) {
                let x = (iu as f32 + 0.5) * Self::STEP;
                let row = ((iu + (1 << 19)) as u64) & 0xF_FFFF;
                // Only where the row can be inside: from the lowest to the highest of the edges that cross it,
                // a point more at each end for what rounding does.
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for (p, q) in [(a, b), (b, c), (c, a)] {
                    let (d, along) = (q[u] - p[u], x - p[u]);
                    if d != 0.0 && (along / d) >= -0.01 && (along / d) <= 1.01 {
                        let y = p[w] + (q[w] - p[w]) * (along / d);
                        (lo, hi) = (lo.min(y), hi.max(y));
                    }
                }
                if lo > hi {
                    continue;
                }
                let first = from(w).max((lo / Self::STEP - 1.6).ceil() as i32);
                let last = to(w).min((hi / Self::STEP + 0.6).floor() as i32);
                for iw in first..=last {
                    let y = (iw as f32 + 0.5) * Self::STEP;
                    let side = |p: [f32; 3], q: [f32; 3]| (q[u] - p[u]) * (y - p[w]) - (q[w] - p[w]) * (x - p[u]);
                    let s = [side(a, b), side(b, c), side(c, a)];
                    if s.iter().all(|s| *s > 0.0) || s.iter().all(|s| *s < 0.0) {
                        let column = ((iw + (1 << 19)) as u64) & 0xF_FFFF;
                        let square = (axis as u64) << 40 | (row >> 3) << 20 | column >> 3;
                        out.all.push((square, ((row & 7) << 3 | column & 7) as u8, a[axis] - (n[u] * (x - a[u]) + n[w] * (y - a[w])) / n[axis], normal));
                    }
                }
            }
        }
        out
    }

    /// Whether what is there already shares a plane with these.
    fn meet(&self, points: &Points) -> bool {
        if self.points.is_empty() {
            return false;
        }
        let (mut square, mut shared) = ((u64::MAX, NONE), 0);
        for p in &points.all {
            if p.0 != square.0 {
                square = (p.0, self.squares.get(&p.0).copied().unwrap_or(NONE));
            }
            if square.1 != NONE && self.has(square.1, p, &points.normals[p.3 as usize]) {
                shared += 1;
                if shared == Self::SHARED {
                    return true;
                }
            }
        }
        false
    }

    /// Whether there is one in a plane with `p`, which faces `n`, in the square `s`.
    fn has(&self, s: u32, p: &(u64, u8, f32, u32), n: &[f32; 3]) -> bool {
        let mut at = self.heads[s as usize][p.1 as usize];
        while let Some(q) = self.points.get(at as usize) {
            if (q.high - p.2).abs() < Self::NEAR && (0..3).map(|k| self.normals[q.normal as usize][k] * n[k]).sum::<f32>() > 0.995 {
                return true;
            }
            at = q.before;
        }
        false
    }

    /// Whether a part has surface in one plane with its own.
    fn folded(points: &Points) -> bool {
        thread_local!(static OWN: std::cell::RefCell<Planes> = std::cell::RefCell::default());
        OWN.with_borrow_mut(|own| {
            own.squares.clear();
            own.heads.clear();
            own.points.clear();
            own.normals.clear();
            own.normals.extend(&points.normals);
            let (mut square, mut shared) = ((u64::MAX, NONE), 0);
            for p in &points.all {
                if p.0 != square.0 {
                    square = (p.0, own.square(p.0));
                }
                if own.has(square.1, p, &points.normals[p.3 as usize]) {
                    shared += 1;
                    if shared == Self::SHARED {
                        return true;
                    }
                }
                own.add(square.1, p, 0);
            }
            false
        })
    }

    fn square(&mut self, number: u64) -> u32 {
        *self.squares.entry(number).or_insert_with(|| {
            self.heads.push([NONE; 64]);
            self.heads.len() as u32 - 1
        })
    }

    fn add(&mut self, s: u32, p: &(u64, u8, f32, u32), normals: u32) {
        let head = &mut self.heads[s as usize][p.1 as usize];
        self.points.push(At { high: p.2, normal: normals + p.3, before: *head });
        *head = self.points.len() as u32 - 1;
    }

    fn put(&mut self, points: &Points) {
        let normals = self.normals.len() as u32;
        self.normals.extend(&points.normals);
        self.points.reserve(points.all.len());
        let mut square = (u64::MAX, NONE);
        for p in &points.all {
            if p.0 != square.0 {
                square = (p.0, self.square(p.0));
            }
            self.add(square.1, p, normals);
        }
    }
}

/// A part's pieces that share no corner (its place, way and place in the texture), each as its triangles: the one furthest back the way
/// it faces first, by its places before they are rounded.
fn islands(vertices: &[Vertex], indices: &[u32]) -> Vec<Vec<u32>> {
    let mut first: HashMap<([u32; 3], [u32; 3], [u32; 2]), usize> = HashMap::new();
    let same = |v: &Vertex| (v.0.map(f32::to_bits), v.1.map(f32::to_bits), v.2.map(f32::to_bits));
    let mut up: Vec<usize> = (0..vertices.len()).map(|i| *first.entry(same(&vertices[i])).or_insert(i)).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    let whole = |t: &&[u32]| t.iter().all(|&i| (i as usize) < vertices.len());
    for t in indices.chunks_exact(3).filter(whole) {
        let a = root(&mut up, t[0] as usize);
        for &i in &t[1..] {
            let b = root(&mut up, i as usize);
            up[b] = a;
        }
    }
    let mut at: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<(Vec<u32>, [f32; 3], [f32; 3], f32)> = Vec::new();
    for t in indices.chunks_exact(3).filter(whole) {
        let k = *at.entry(root(&mut up, t[0] as usize)).or_insert(out.len());
        if k == out.len() {
            out.push(Default::default());
        }
        let [a, b, c] = [0, 1, 2].map(|k| vertices[t[k] as usize].0);
        let (e, f): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i]));
        let n = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]];
        let l = n.iter().map(|x| x * x).sum::<f32>().sqrt();
        let o = &mut out[k];
        o.0.extend(t);
        for i in 0..3 {
            o.1[i] += n[i];
            o.2[i] += (a[i] + b[i] + c[i]) / 3.0 * l;
        }
        o.3 += l;
    }
    let ahead = |o: &(Vec<u32>, [f32; 3], [f32; 3], f32)| {
        let l = o.1.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
        (0..3).map(|i| o.1[i] / l * o.2[i] / o.3.max(1e-6)).sum::<f32>()
    };
    out.sort_by(|a, b| ahead(a).total_cmp(&ahead(b)));
    out.into_iter().map(|o| o.0).collect()
}

struct Builder {
    key: Key,
    vertices: Vec<u8>,
    indices: Vec<u32>,
    welded: HashMap<[u8; VERTEX_BYTES], u32, Quick>,
    seen: HashSet<[u32; 3], Quick>,
    planes: Planes,
}

impl Builder {
    fn new(key: Key) -> Builder {
        Builder { key, vertices: Vec::new(), indices: Vec::new(), welded: HashMap::default(), seen: HashSet::default(), planes: Planes::default() }
    }

    fn count(&self) -> usize {
        self.welded.len()
    }

    /// Whether every triangle of a part is here already.
    fn has(&self, vertices: &[Vertex], indices: &[u32], off: [f32; 2]) -> bool {
        let mut packed = Vec::with_capacity(VERTEX_BYTES);
        let mut place = |i: u32| {
            let (p, nrm, uv, c) = *vertices.get(i as usize)?;
            packed.clear();
            pack_vertex(&mut packed, p, nrm, [uv[0] - off[0], uv[1] - off[1]], self.key.uv_exp, c);
            self.welded.get(&packed[..]).copied()
        };
        indices.chunks_exact(3).all(|t| {
            let [Some(a), Some(b), Some(c)] = [place(t[0]), place(t[1]), place(t[2])] else { return false };
            let at = [a, b, c];
            let first = (0..3).min_by_key(|&k| at[k]).unwrap();
            self.seen.contains(&[at[first], at[(first + 1) % 3], at[(first + 2) % 3]])
        })
    }

    fn position(&self, i: usize) -> [f32; 3] {
        let v = &self.vertices[i * VERTEX_BYTES..];
        std::array::from_fn(|k| i16::from_le_bytes([v[k * 2], v[k * 2 + 1]]) as f32 * POS_SCALE)
    }

    /// The batch, its vertices in the order they are first used, and its levels' indices.
    fn finish(self, detail: Detail) -> (Batch, Vec<u8>, [Vec<u16>; 4]) {
        let n = self.count();
        let near = meshopt::optimize_vertex_cache(&self.indices, n);
        let mut levels = [near, Vec::new(), Vec::new(), Vec::new()];
        let horizon = nvv_cooked::HORIZON_LOD_ERRORS.map(|e| e / nvv_cooked::HORIZON_SCALE);
        if matches!(self.key.tier, Tier::Large | Tier::Medium | Tier::Small) && matches!(self.key.alpha, AlphaKind::Opaque | AlphaKind::Test) {
            match detail {
                Detail::Cell => self.simplify(&mut levels, LOD_ERRORS, Shapes::SEEN),
                Detail::Distant => self.simplify(&mut levels, DISTANT_LOD_ERRORS, 3.0),
                Detail::Horizon => self.simplify(&mut levels, [horizon[0], horizon[1], 0.0, 0.0], 3.0),
            }
        } else if detail == Detail::Distant && self.key.tier == Tier::TerrainBase {
            self.simplify(&mut levels, [0.0, 0.0, DISTANT_LOD_ERRORS[2], DISTANT_LOD_ERRORS[3]], Shapes::SEEN);
        } else if detail == Detail::Horizon && self.key.tier == Tier::TerrainBase {
            // The first is made before the land is cut.
            self.simplify(&mut levels, [0.0, horizon[1], 0.0, 0.0], Shapes::SEEN);
        }
        // The order of first use (meshopt-rs 0.4's fetch remap is shortened to the unique
        // count, so it cannot be indexed by old vertex: done here instead).
        let mut place = vec![u32::MAX; n];
        let mut vertices = Vec::with_capacity(self.vertices.len());
        for &i in &levels[0] {
            let slot = &mut place[i as usize];
            if *slot == u32::MAX {
                *slot = (vertices.len() / VERTEX_BYTES) as u32;
                vertices.extend_from_slice(&self.vertices[i as usize * VERTEX_BYTES..(i as usize + 1) * VERTEX_BYTES]);
            }
        }
        let levels = levels.map(|l| l.iter().map(|&i| place[i as usize] as u16).collect());
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in (0..n).map(|i| self.position(i)) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let center: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) * 0.5);
        let away = |p: [f32; 3]| (0..3).map(|k| (p[k] - center[k]).powi(2)).sum::<f32>();
        let radius = (0..n).map(|i| away(self.position(i))).fold(0.0, f32::max).sqrt();
        let k = self.key;
        let batch = Batch {
            texture: k.texture,
            alpha: k.alpha,
            alpha_ref: k.alpha_ref,
            tier: k.tier,
            cell: k.cell,
            two_sided: k.two_sided,
            unlit: k.unlit,
            emit: k.emit,
            lies: 0,
            uv_exp: k.uv_exp,
            center,
            radius,
            page: 0,
            lods: Default::default(),
        };
        (batch, vertices, levels)
    }

    /// Fills the levels, each from the one before it that was kept: the first too when an error
    /// is allowed there. A level that saves under a seventh of the triangles stays empty. A
    /// shape longer than `seen` times the error stays. The ground keeps its edge, where the
    /// next square begins.
    fn simplify(&self, levels: &mut [Vec<u32>; 4], errors: [f32; 4], seen: f32) {
        let options = if self.key.tier == Tier::TerrainBase { meshopt::SimplifyOptions::LockBorder } else { meshopt::SimplifyOptions::None };
        let n = self.count();
        let positions: Vec<[f32; 3]> = (0..n).map(|i| self.position(i)).collect();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &positions {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let extent = (0..3).map(|k| hi[k] - lo[k]).fold(1.0, f32::max);
        // Normal, texture coordinates, colour: how far each may go off counts as much as the
        // level's whole error in position.
        let uv = nvv_cooked::UV_STEP * (1u32 << self.key.uv_exp) as f32;
        let mut attributes = Vec::with_capacity(n * 9);
        for v in self.vertices.chunks_exact(VERTEX_BYTES) {
            attributes.extend(unfold([v[NORMAL_AT] as i8, v[NORMAL_AT + 1] as i8]).map(|x| x / 0.35));
            attributes.extend([0, 2].map(|k| i16::from_le_bytes([v[UV_AT + k], v[UV_AT + k + 1]]) as f32 * uv / 0.03));
            attributes.extend((0..4).map(|k| v[COLOR_AT + k] as f32 / 255.0 / 0.12));
        }
        let shapes = Shapes::new(&levels[0], &positions);
        let mut from = levels[0].clone();
        for (l, error) in errors.iter().enumerate().filter(|(_, e)| **e > 0.0) {
            let simpler = |from: &[u32], error: f32| {
                let relative = error / extent;
                meshopt::simplify_with_attributes_and_locks_decoder(from, &positions, &attributes, &[relative; 9], 9 * 4, &vec![false; n], 0, relative, options, None)
            };
            // The shapes that spoils are tried again more carefully before they stay as they are: a palisade's logs
            // kept all their sides at any distance, two thirds of Jacobstown's triangles.
            let (mut less, mut left) = shapes.part(&from, simpler(&from, *error), &positions, *error, seen);
            for share in [0.5, 0.25] {
                if left.is_empty() {
                    break;
                }
                let (good, spoiled) = shapes.part(&left, simpler(&left, error * share), &positions, *error, seen);
                less.extend(good);
                left = spoiled;
            }
            less.extend(left);
            if less.len() * 7 <= from.len() * 6 && !less.is_empty() {
                from = meshopt::optimize_vertex_cache(&less, n);
                levels[l].clone_from(&from);
            }
        }
    }
}

/// The separate shapes of a batch (a beam, a post, a wall), told by the corners they share.
/// Simplifying flattens or drops a thin one, however long, as soon as it is thinner than the
/// error allowed: a rail vanished from between its posts. A shape is kept whole instead.
pub(crate) struct Shapes {
    /// Each vertex's shape.
    of: Vec<u32>,
}

/// How large a shape was and is: its box and its surface.
#[derive(Clone, Copy)]
struct Size {
    lo: [f32; 3],
    hi: [f32; 3],
    area: f32,
}

impl Shapes {
    /// A shape longer than this many times the error (so many pixels where the level is first
    /// drawn) must stay.
    pub(crate) const SEEN: f32 = 6.0;
    /// It may lose this many times the error off a side, and this share of its surface.
    const SHORTER: f32 = 1.5;
    const SURFACE_LEFT: f32 = 0.75;

    pub(crate) fn new(indices: &[u32], positions: &[[f32; 3]]) -> Shapes {
        let mut of: Vec<u32> = (0..positions.len() as u32).collect();
        fn root(of: &mut [u32], mut i: u32) -> u32 {
            while of[i as usize] != i {
                of[i as usize] = of[of[i as usize] as usize];
                i = of[i as usize];
            }
            i
        }
        // Vertices at one place (an edge of the texture or of the shading) are one corner.
        let mut first: HashMap<[u32; 3], u32> = HashMap::new();
        for (i, p) in positions.iter().enumerate() {
            let j = *first.entry(p.map(f32::to_bits)).or_insert(i as u32);
            let (a, b) = (root(&mut of, i as u32), root(&mut of, j));
            of[a as usize] = b;
        }
        for t in indices.chunks_exact(3) {
            for k in 1..3 {
                let (a, b) = (root(&mut of, t[0]), root(&mut of, t[k]));
                of[a as usize] = b;
            }
        }
        for i in 0..of.len() as u32 {
            let r = root(&mut of, i);
            of[i as usize] = r;
        }
        Shapes { of }
    }

    /// The triangles of the shapes that stand at least `tall` high, or `tower` and higher than
    /// they are wide.
    pub(crate) fn landmarks(&self, indices: &[u32], positions: &[[f32; 3]], tall: f32, tower: f32) -> Vec<u32> {
        let sizes = self.sizes(indices, positions);
        let keep = |t: &[u32]| {
            let s = &sizes[&self.of[t[0] as usize]];
            let [wide, deep, high] = std::array::from_fn(|k| s.hi[k] - s.lo[k]);
            high >= tall || (high >= tower && high > wide.max(deep))
        };
        indices.chunks_exact(3).filter(|t| keep(t)).flatten().copied().collect()
    }

    fn sizes(&self, indices: &[u32], positions: &[[f32; 3]]) -> HashMap<u32, Size> {
        let mut out: HashMap<u32, Size> = HashMap::new();
        for t in indices.chunks_exact(3) {
            let s = out.entry(self.of[t[0] as usize]).or_insert(Size { lo: [f32::MAX; 3], hi: [f32::MIN; 3], area: 0.0 });
            let p = [t[0], t[1], t[2]].map(|i| positions[i as usize]);
            for q in p {
                for k in 0..3 {
                    s.lo[k] = s.lo[k].min(q[k]);
                    s.hi[k] = s.hi[k].max(q[k]);
                }
            }
            let (u, v): ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| p[1][k] - p[0][k]), std::array::from_fn(|k| p[2][k] - p[0][k]));
            s.area += 0.5 * (0..3).map(|k| (u[(k + 1) % 3] * v[(k + 2) % 3] - u[(k + 2) % 3] * v[(k + 1) % 3]).powi(2)).sum::<f32>().sqrt();
        }
        out
    }

    /// `less`, made from `from`, with the shapes it spoiled as they are in `from`.
    pub(crate) fn keep_whole(&self, from: &[u32], less: Vec<u32>, positions: &[[f32; 3]], error: f32, seen: f32) -> Vec<u32> {
        let (mut less, whole) = self.part(from, less, positions, error, seen);
        less.extend(whole);
        less
    }

    /// `less`, made from `from`, without the shapes it spoiled; and those as they are in `from`.
    fn part(&self, from: &[u32], less: Vec<u32>, positions: &[[f32; 3]], error: f32, seen: f32) -> (Vec<u32>, Vec<u32>) {
        let (was, now) = (self.sizes(from, positions), self.sizes(&less, positions));
        let spoiled: HashSet<u32> = was
            .iter()
            .filter(|(shape, w)| {
                let long = (0..3).map(|k| w.hi[k] - w.lo[k]).fold(0.0, f32::max);
                long > seen * error
                    && now.get(shape).is_none_or(|n| {
                        n.area < w.area * Self::SURFACE_LEFT || (0..3).any(|k| n.lo[k] - w.lo[k] > error * Self::SHORTER || w.hi[k] - n.hi[k] > error * Self::SHORTER)
                    })
            })
            .map(|(shape, _)| *shape)
            .collect();
        if spoiled.is_empty() {
            return (less, Vec::new());
        }
        let of = |t: &[u32]| spoiled.contains(&self.of[t[0] as usize]);
        (less.chunks_exact(3).filter(|t| !of(t)).flatten().copied().collect(), from.chunks_exact(3).filter(|t| of(t)).flatten().copied().collect())
    }
}

/// The normal of two octahedral bytes.
fn unfold(o: [i8; 2]) -> [f32; 3] {
    let (x, y) = (o[0] as f32 / 127.0, o[1] as f32 / 127.0);
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    let off = |v: f32| if v >= 0.0 { v - t } else { v + t };
    let n = [off(x), off(y), z];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    n.map(|v| v / l)
}

/// How far the edge of a piece of distant land hangs down, to close the crack to its neighbour.
pub const SKIRT: f32 = 800.0;

/// The game's distant land hangs its edges down to one depth far under the world (-14,098 in
/// the Mojave), more than a vertex' height can span: a whole square came out flat. Each such
/// corner comes up to [`SKIRT`] below the land's over it.
pub fn shorten_skirts(positions: &mut [[f32; 3]]) {
    let at = |p: &[f32; 3]| (p[0].round() as i32, p[1].round() as i32);
    let mut top: HashMap<(i32, i32), f32> = HashMap::new();
    for p in positions.iter() {
        top.entry(at(p)).and_modify(|z| *z = z.max(p[2])).or_insert(p[2]);
    }
    for p in positions.iter_mut() {
        p[2] = p[2].max(top[&at(p)] - SKIRT);
    }
}

/// The triangles that are more than a skirt: those that cover ground.
pub fn without_skirts(indices: &[u32], positions: &[[f32; 3]]) -> Vec<u32> {
    let covers = |t: &[u32]| {
        let [a, b, c] = [0, 1, 2].map(|k| positions[t[k] as usize]);
        ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() > 1.0
    };
    indices.chunks_exact(3).filter(|t| covers(t)).flatten().copied().collect()
}

/// Skirts of its own for a piece of land cut to a rectangle: every edge on the rectangle's
/// border hangs down, seen from outside.
pub fn skirts(land: &[Vertex], lo: [f32; 2], hi: [f32; 2]) -> Vec<Vertex> {
    let mut out = Vec::new();
    for t in land.chunks_exact(3) {
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            if (0..2).any(|k| a.0[k] == b.0[k] && (a.0[k] == lo[k] || a.0[k] == hi[k])) {
                let down = |v: Vertex| ([v.0[0], v.0[1], v.0[2] - SKIRT], v.1, v.2, v.3);
                out.extend([a, down(a), down(b), a, down(b), b]);
            }
        }
    }
    out
}

/// The triangles of a piece of land with the surface at most `error` off, its edge kept.
pub fn coarser(indices: &[u32], positions: &[[f32; 3]], error: f32) -> Vec<u32> {
    let extent = (0..3)
        .map(|k| positions.iter().fold((f32::MAX, f32::MIN), |r, p| (r.0.min(p[k]), r.1.max(p[k]))))
        .fold(1.0, |m: f32, r| m.max(r.1 - r.0));
    meshopt::simplify_decoder(indices, positions, 0, error / extent, meshopt::SimplifyOptions::LockBorder, None)
}

/// The part of a triangle within a rectangle of the ground, as triangles.
pub fn within(t: &[Vertex; 3], lo: [f32; 2], hi: [f32; 2]) -> Vec<Vertex> {
    let mut shape: Vec<Vertex> = t.to_vec();
    for k in 0..2 {
        for (side, at) in [(1.0, lo[k]), (-1.0, hi[k])] {
            let depth = |v: &Vertex| (v.0[k] - at) * side;
            let mut kept = Vec::with_capacity(shape.len() + 1);
            for i in 0..shape.len() {
                let (a, b) = (shape[i], shape[(i + 1) % shape.len()]);
                let (da, db) = (depth(&a), depth(&b));
                if da >= 0.0 {
                    kept.push(a);
                }
                if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                    // From the same end for both sides of the border: the same point.
                    let (a, b, da, db) = if da > 0.0 { (a, b, da, db) } else { (b, a, db, da) };
                    let f = da / (da - db);
                    let mix = |x: f32, y: f32| x + (y - x) * f;
                    let mut p: [f32; 3] = std::array::from_fn(|j| mix(a.0[j], b.0[j]));
                    p[k] = at;
                    kept.push((
                        p,
                        std::array::from_fn(|j| mix(a.1[j], b.1[j])),
                        std::array::from_fn(|j| mix(a.2[j], b.2[j])),
                        std::array::from_fn(|j| mix(a.3[j] as f32, b.3[j] as f32).round() as u8),
                    ));
                }
            }
            shape = kept;
        }
    }
    (1..shape.len().saturating_sub(1)).flat_map(|i| [shape[0], shape[i], shape[i + 1]]).collect()
}

/// What the batches' levels are for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Detail {
    /// A cell's, seen from anywhere: [`LOD_ERRORS`].
    #[default]
    Cell,
    /// A distant square's: [`DISTANT_LOD_ERRORS`].
    Distant,
    /// The horizon's: [`nvv_cooked::HORIZON_LOD_ERRORS`].
    Horizon,
}

/// Gathers shapes by [`Key`] into batches.
#[derive(Default)]
pub struct Batches {
    open: HashMap<Key, Builder>,
    done: Vec<Builder>,
    pub saved: Saved,
    pub detail: Detail,
}

/// Cell-local position, normal, texture coordinates, colour.
pub type Vertex = ([f32; 3], [f32; 3], [f32; 2], [u8; 4]);

impl Batches {
    pub fn add(&mut self, key: Key, n: usize, vertex: impl FnMut(usize) -> Vertex, indices: &[u32], ground: Option<&Ground>) {
        if n > u16::MAX as usize {
            return; // a single part this large does not exist in the base game's scenery
        }
        let vertices: Vec<Vertex> = (0..n).map(vertex).collect();
        // Whole repeats of the texture off, so that the coordinates stay small and exact.
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for v in indices.iter().filter_map(|&i| vertices.get(i as usize)) {
            for k in 0..2 {
                lo[k] = lo[k].min(v.2[k]);
                hi[k] = hi[k].max(v.2[k]);
            }
        }
        let off: [f32; 2] = std::array::from_fn(|k| ((lo[k] + hi[k]) * 0.5).floor());
        let reach = (0..2).map(|k| (hi[k] - off[k]).abs().max((lo[k] - off[k]).abs())).fold(0.0, f32::max);
        let key = Key { uv_exp: nvv_cooked::uv_exp_for(reach), ..key };
        // Over what is in its plane, unless that is the very same piece again.
        let parted = self.detail == Detail::Cell && matches!(key.tier, Tier::Large | Tier::Medium | Tier::Small) && matches!(key.alpha, AlphaKind::Opaque | AlphaKind::Test);
        if !parted {
            return self.put(key, &vertices, indices, off, Points::default(), ground);
        }
        let points = Planes::of(&vertices, indices);
        if !Planes::folded(&points) {
            return self.put(key, &vertices, indices, off, points, ground);
        }
        // A heap of papers in one mesh, a tenth of a unit between them: each on its own, the lowest first.
        for piece in islands(&vertices, indices) {
            let points = Planes::of(&vertices, &piece);
            self.put(key, &vertices, &piece, off, points, ground);
        }
    }

    /// Puts a piece into its look's batch, or into the one over it ([`Key::over`]).
    fn put(&mut self, mut key: Key, vertices: &[Vertex], indices: &[u32], off: [f32; 2], points: Points, ground: Option<&Ground>) {
        let n = vertices.len();
        while key.over < MOST_OVER && self.open.get(&key).is_some_and(|b| b.planes.meet(&points) && !b.has(vertices, indices, off)) {
            key.over += 1;
        }

        if self.open.get(&key).is_some_and(|b| b.count() > 0 && b.count() + n.min(indices.len()) > MAX_BATCH_VERTICES) {
            self.done.extend(self.open.remove(&key));
        }
        let b = self.open.entry(key).or_insert_with(|| Builder::new(key));
        b.planes.put(&points);
        let mut place = vec![u32::MAX; n];
        let mut packed = Vec::with_capacity(VERTEX_BYTES);
        for t in indices.chunks_exact(3) {
            let corners = [t[0] as usize, t[1] as usize, t[2] as usize];
            if corners.iter().any(|&i| i >= n) {
                continue;
            }
            if ground.is_some_and(|g| g.buries(corners.map(|i| vertices[i].0))) {
                self.saved.buried += 1;
                continue;
            }
            let at = corners.map(|i| {
                if place[i] == u32::MAX {
                    let (p, nrm, uv, c) = vertices[i];
                    packed.clear();
                    pack_vertex(&mut packed, p, nrm, [uv[0] - off[0], uv[1] - off[1]], key.uv_exp, c);
                    let v: [u8; VERTEX_BYTES] = packed[..].try_into().unwrap();
                    let next = b.welded.len() as u32;
                    place[i] = *b.welded.entry(v).or_insert_with(|| {
                        b.vertices.extend_from_slice(&v);
                        next
                    });
                }
                place[i]
            });
            let spot = |i: u32| &b.vertices[i as usize * VERTEX_BYTES..i as usize * VERTEX_BYTES + NORMAL_AT];
            if spot(at[0]) == spot(at[1]) || spot(at[1]) == spot(at[2]) || spot(at[2]) == spot(at[0]) {
                self.saved.empty += 1;
                continue;
            }
            // The same triangle again adds nothing, unless it is blended over itself.
            if matches!(key.alpha, AlphaKind::Opaque | AlphaKind::Test) {
                let first = (0..3).min_by_key(|&k| at[k]).unwrap();
                if !b.seen.insert([at[first], at[(first + 1) % 3], at[(first + 2) % 3]]) {
                    self.saved.repeated += 1;
                    continue;
                }
            }
            b.indices.extend(at);
        }
    }

    /// Puts the batches into `cell` in drawing order.
    pub fn finish(mut self, cell: &mut CookedCell) {
        self.done.extend(self.open.into_values());
        self.done.retain(|b| !b.indices.is_empty());
        self.done.sort_by_key(|b| b.key.order());
        cell.add_batches(self.done.into_iter().map(|b| b.finish(self.detail)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(x: f32, y: f32, z: f32) -> Vertex {
        ([x, y, z], [0.0, 0.0, 1.0], [x / 256.0, y / 256.0], [255; 4])
    }

    /// A square of `n` x `n` quads, `size` across, at height `z`.
    fn sheet(n: u32, size: f32, z: f32) -> (Vec<Vertex>, Vec<u32>) {
        let step = size / n as f32;
        let mut v = Vec::new();
        let mut i = Vec::new();
        for r in 0..=n {
            for c in 0..=n {
                v.push(flat(c as f32 * step, r as f32 * step, z));
                if r < n && c < n {
                    let a = r * (n + 1) + c;
                    i.extend([a, a + 1, a + n + 2, a, a + n + 2, a + n + 1]);
                }
            }
        }
        (v, i)
    }

    fn bake(batches: Batches) -> CookedCell {
        let mut c = CookedCell::default();
        batches.finish(&mut c);
        c
    }

    fn key() -> Key {
        Key::new(3, 0, AlphaKind::Opaque, 0, Tier::Large)
    }

    /// Coordinate `k` (0 to 2) of every vertex a level uses, in half units.
    fn used(c: &CookedCell, l: nvv_cooked::Span, k: usize) -> Vec<i16> {
        let p = &c.pages[0];
        let at = |i: u16| &p.vertices[i as usize * VERTEX_BYTES + k * 2..];
        p.indices[l.first as usize..(l.first + l.count) as usize].iter().map(|&i| i16::from_le_bytes([at(i)[0], at(i)[1]])).collect()
    }

    #[test]
    fn a_flat_sheet_needs_few_triangles_from_afar_and_is_whole_up_close() {
        let (v, i) = sheet(16, 1024.0, 0.0);
        let mut b = Batches::default();
        b.add(key(), v.len(), |k| v[k], &i, None);
        // The same once more: nothing new.
        b.add(key(), v.len(), |k| v[k], &i, None);
        assert_eq!(b.saved.repeated, 512);
        let c = bake(b);
        assert_eq!((c.batches.len(), c.pages.len(), c.pages[0].vertex_count()), (1, 1, 289));
        let l = c.batches[0].lods;
        assert_eq!(l[0].count, 512 * 3);
        assert!(l[1].count <= 8 * 3, "{l:?}");
        assert!(c.batches[0].radius < 725.0);
        // Every level keeps the sheet's outline.
        for l in l {
            let x = used(&c, l, 0);
            assert_eq!((x.iter().min(), x.iter().max()), (Some(&0), Some(&2048)));
        }
    }

    #[test]
    fn papers_over_papers_are_told_apart_and_floors_side_by_side_are_not() {
        let at = |x: f32, z: f32, turn: bool| {
            let (mut v, i) = sheet(1, 64.0, z);
            v.iter_mut().for_each(|p| p.0 = if turn { [x + 64.0 - p.0[1], p.0[0], z] } else { [x + p.0[0], p.0[1], z] });
            (v, i)
        };
        let batches = |pieces: &[(f32, f32, bool)]| {
            let mut b = Batches::default();
            for &(x, z, turn) in pieces {
                let (v, i) = at(x, z, turn);
                b.add(key(), v.len(), |k| v[k], &i, None);
            }
            bake(b)
        };
        // Tiles that meet, one a step higher, and the same one twice: one batch as before.
        assert_eq!(batches(&[(0.0, 0.0, false), (64.0, 0.0, false), (0.0, 1.0, false), (0.0, 0.0, false)]).batches.len(), 1);
        // One laid across the first is another, and lifted over it.
        let c = batches(&[(0.0, 0.0, false), (32.0, 0.1, true), (64.0, 0.0, false)]);
        assert_eq!(c.batches.iter().map(|b| b.lods[0].count).collect::<Vec<_>>(), [12, 6]);
        assert_eq!(nvv_cooked::lying::find(&c, true), [(1, 1)]);
        // Two in one mesh, the upper one first in it.
        let ((mut v, mut i), (w, j)) = (at(32.0, 0.1, true), at(0.0, 0.0, false));
        i.extend(j.iter().map(|k| k + v.len() as u32));
        v.extend(w);
        let mut b = Batches::default();
        b.add(key(), v.len(), |k| v[k], &i, None);
        let c = bake(b);
        assert_eq!(c.batches.iter().map(|b| b.center[0]).collect::<Vec<_>>(), [32.0, 64.0]);
        // One over the other in a mesh of thousands of corners: no batch of its own for each piece.
        let (mut v, mut i) = sheet(100, 1600.0, 0.0);
        for k in 0..200 {
            let first = v.len() as u32;
            v.extend([(0.0, 0.0), (24.0, 0.0), (24.0, 24.0)].map(|(x, y)| flat(x + (k % 20) as f32 * 40.0, y + (k / 20) as f32 * 40.0, 0.1)));
            i.extend([first, first + 1, first + 2]);
        }
        let mut b = Batches::default();
        b.add(key(), v.len(), |k| v[k], &i, None);
        assert_eq!(bake(b).batches.len(), 2);
        // A heap of them: as many as can be lifted apart.
        assert_eq!(batches(&[(0.0, 0.0, false), (8.0, 0.0, false), (16.0, 0.0, false), (24.0, 0.0, false), (32.0, 0.0, false)]).batches.len(), 4);
    }

    #[test]
    fn a_ridge_stays_within_the_levels_error() {
        let (mut v, i) = sheet(16, 1024.0, 0.0);
        v.iter_mut().for_each(|p| p.0[2] = 100.0 - (p.0[0] - 512.0).abs() * 0.2);
        let mut b = Batches::default();
        b.add(key(), v.len(), |k| v[k], &i, None);
        let c = bake(b);
        for (l, e) in c.batches[0].lods.iter().zip(LOD_ERRORS) {
            let top = *used(&c, *l, 2).iter().max().unwrap() as f32 * POS_SCALE;
            assert!(top >= 100.0 - e, "{top} at {e}");
        }
    }

    #[test]
    fn distant_ground_meets_its_neighbour_at_every_level() {
        // A rough sheet: its edge must not move, or sky shows between two squares.
        let (mut v, i) = sheet(32, 4096.0, 0.0);
        v.iter_mut().for_each(|p| p.0[2] = 40.0 * ((p.0[0] * 0.01).sin() + (p.0[1] * 0.013).cos()));
        let mut b = Batches { detail: Detail::Distant, ..Default::default() };
        b.add(Key::new(0, 0, AlphaKind::Opaque, 0, Tier::TerrainBase), v.len(), |k| v[k], &i, None);
        let c = bake(b);
        let l = c.batches[0].lods;
        // Whole where the drawing sinks it; far fewer from afar.
        assert_eq!((l[0].count, l[1].count), (2048 * 3, 2048 * 3));
        assert!(l[3].count < l[0].count / 3, "{l:?}");
        let edge = |l| {
            let (x, y, z) = (used(&c, l, 0), used(&c, l, 1), used(&c, l, 2));
            let far = *x.iter().max().unwrap();
            let mut e: Vec<_> = (0..x.len()).filter(|&k| x[k] == 0 || y[k] == 0 || x[k] == far || y[k] == far).map(|k| (x[k], y[k], z[k])).collect();
            e.sort_unstable();
            e.dedup();
            e
        };
        assert_eq!(edge(l[0]).len(), 128);
        assert_eq!(edge(l[3]), edge(l[0]));
    }

    #[test]
    fn land_cut_along_squares_is_all_there_once() {
        let t = [flat(-30.0, 10.0, 0.0), flat(90.0, 20.0, 50.0), flat(20.0, 95.0, 10.0)];
        let area = |v: &[Vertex]| v.chunks_exact(3).map(|t| ((t[1].0[0] - t[0].0[0]) * (t[2].0[1] - t[0].0[1]) - (t[2].0[0] - t[0].0[0]) * (t[1].0[1] - t[0].0[1])) * 0.5).sum::<f32>();
        let mut sum = 0.0;
        for x in -1..3 {
            for y in 0..3 {
                let lo = [x as f32 * 40.0, y as f32 * 40.0];
                let part = within(&t, lo, [lo[0] + 40.0, lo[1] + 40.0]);
                assert!(part.iter().all(|v| (0..2).all(|k| v.0[k] >= lo[k] && v.0[k] <= lo[k] + 40.0)));
                assert!(part.chunks_exact(3).all(|t| area(t) >= -1e-3));
                sum += area(&part);
            }
        }
        assert!((sum - area(&t)).abs() < 0.1, "{sum} of {}", area(&t));
        assert!(within(&t, [200.0, 200.0], [240.0, 240.0]).is_empty());
    }

    #[test]
    fn skirts_hang_just_below_the_land_and_face_outward() {
        let mut p = vec![[0.0, 0.0, 9000.0], [100.0, 0.0, 9500.0], [0.0, 100.0, 9100.0], [0.0, 0.0, -14098.0], [100.0, 0.0, -14098.0]];
        let i = [0, 1, 2, 0, 3, 4, 0, 4, 1];
        shorten_skirts(&mut p);
        assert_eq!([p[0][2], p[3][2], p[4][2]], [9000.0, 9000.0 - SKIRT, 9500.0 - SKIRT]);
        assert_eq!(without_skirts(&i, &p), [0, 1, 2]);
        let s = skirts(&[flat(0.0, 0.0, 9000.0), flat(100.0, 0.0, 9500.0), flat(50.0, 50.0, 9100.0)], [0.0, 0.0], [100.0, 100.0]);
        assert_eq!(s.len(), 6);
        for t in s.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|k| t[k].0);
            let y = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
            assert!(y < 0.0);
        }
    }

    /// A closed box from `lo` to `hi`, each side of its own.
    fn beam(lo: [f32; 3], hi: [f32; 3]) -> (Vec<Vertex>, Vec<u32>) {
        let (mut v, mut i) = (Vec::new(), Vec::new());
        for k in 0..3 {
            for (side, n) in [(lo[k], -1.0), (hi[k], 1.0)] {
                let a = v.len() as u32;
                for (u, w) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                    let mut p = [0.0; 3];
                    p[k] = side;
                    p[(k + 1) % 3] = [lo, hi][u][(k + 1) % 3];
                    p[(k + 2) % 3] = [lo, hi][w][(k + 2) % 3];
                    let mut normal = [0.0; 3];
                    normal[k] = n;
                    v.push((p, normal, [u as f32, w as f32], [255; 4]));
                }
                i.extend([a, a + 1, a + 2, a, a + 2, a + 3]);
            }
        }
        (v, i)
    }

    #[test]
    fn a_thin_rail_stays_whole_at_every_level() {
        let mut b = Batches::default();
        // Something that simplifies well beside it, so that the levels are made at all.
        let (v, i) = sheet(16, 1024.0, 0.0);
        b.add(key(), v.len(), |k| v[k], &i, None);
        let (v, i) = beam([0.0, 500.0, 200.0], [1000.0, 503.0, 203.0]);
        b.add(key(), v.len(), |k| v[k], &i, None);
        let c = bake(b);
        let l = c.batches[0].lods;
        assert!(l[3].count < l[0].count / 4, "{l:?}");
        for l in l {
            let (x, z) = (used(&c, l, 0), used(&c, l, 2));
            let rail: Vec<i16> = x.iter().zip(&z).filter(|(_, z)| **z >= 400).map(|(x, _)| *x).collect();
            assert_eq!((rail.iter().min(), rail.iter().max()), (Some(&0), Some(&2000)), "{l:?}");
            let heights: HashSet<i16> = z.iter().copied().filter(|z| *z >= 400).collect();
            assert_eq!(heights.len(), 2, "flattened: {l:?}");
        }
    }

    #[test]
    fn only_what_is_under_the_ground_goes() {
        let heights = vec![500.0; LAND_VERTS];
        let g = Ground::new(&heights, 300.0).unwrap(); // local height 200
        let mut b = Batches::default();
        for z in [100.0, 195.0, 210.0] {
            let (v, i) = sheet(2, 400.0, z);
            b.add(key(), v.len(), |k| v[k], &i, Some(&g));
        }
        assert_eq!(b.saved.buried, 8);
        // Past the cell's edge there is no telling.
        let (v, i) = sheet(1, 4000.0, 0.0);
        b.add(key(), v.len(), |k| v[k], &i, Some(&g));
        assert_eq!(b.saved.buried, 8);
        // A pit between the corners of a large triangle.
        let mut heights = vec![500.0; LAND_VERTS];
        heights[20 * 33 + 20] = 0.0;
        let g = Ground::new(&heights, 0.0).unwrap();
        assert!(!g.buries([[300.0, 300.0, 400.0], [1300.0, 300.0, 400.0], [300.0, 1300.0, 400.0]]));
        assert!(g.buries([[-900.0, -900.0, 400.0], [-500.0, -900.0, 400.0], [-900.0, -500.0, 400.0]]));
    }

    #[test]
    fn normals_fold_back() {
        for n in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.6, -0.48, 0.64], [-0.36, 0.48, -0.8]] {
            let m = unfold(nvv_cooked::octahedral(n));
            let dot: f32 = (0..3).map(|k| n[k] * m[k]).sum();
            assert!(dot > 0.9995, "{n:?} {m:?}");
        }
    }

    #[test]
    fn texture_coordinates_keep_their_fractions() {
        let mut b = Batches::default();
        let uv = [[4000.25, -7.5], [4001.0, -7.5], [4000.25, -6.0]];
        b.add(key(), 3, |k| ([k as f32 * 10.0, (k * k) as f32, 0.0], [0.0, 0.0, 1.0], uv[k], [255; 4]), &[0, 1, 2], None);
        let c = bake(b);
        assert_eq!(c.batches[0].uv_exp, 0);
        let s = c.batches[0].uv_scale();
        let mut us: Vec<f32> = c.pages[0].vertices.chunks_exact(VERTEX_BYTES).map(|v| i16::from_le_bytes([v[UV_AT], v[UV_AT + 1]]) as f32 * s).collect();
        us.sort_by(f32::total_cmp);
        assert_eq!(us, [0.25, 0.25, 1.0]);
    }
}
