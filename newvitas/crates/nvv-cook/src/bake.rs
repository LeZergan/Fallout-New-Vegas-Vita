//! Turns placed shapes into a cooked cell's batches: what never shows is left out, equal
//! vertices become one, and every batch of objects gets ranges with fewer triangles for when
//! it is far away. The near picture is the same; the Vita's GPU reads and transforms less.

use nvv_cooked::{pack_vertex, AlphaKind, Batch, CookedCell, Tier, COLOR_AT, LAND_VERTS, LOD_ERRORS, NORMAL_AT, POS_SCALE, UV_AT, VERTEX_BYTES};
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
}

impl Key {
    pub fn new(cell: u8, texture: u16, alpha: AlphaKind, alpha_ref: u8, tier: Tier) -> Key {
        Key { tier, alpha, layer: 0, two_sided: false, unlit: false, emit: 0, texture, alpha_ref, cell, uv_exp: 0 }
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
            (_, AlphaKind::Blend | AlphaKind::Add) => 4,
        };
        // The 4 x 4 chunks along a Hilbert curve.
        const CURVE: [u8; 16] = [0, 1, 14, 15, 3, 2, 13, 12, 4, 7, 8, 11, 5, 6, 9, 10];
        let place = CURVE.get(self.cell as usize).copied().unwrap_or(self.cell);
        ((pass, self.layer, self.two_sided, self.unlit, self.emit, self.alpha, self.alpha_ref, self.uv_exp), (self.texture, self.tier, place))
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

struct Builder {
    key: Key,
    vertices: Vec<u8>,
    indices: Vec<u32>,
    welded: HashMap<[u8; VERTEX_BYTES], u32>,
    seen: HashSet<[u32; 3]>,
}

impl Builder {
    fn new(key: Key) -> Builder {
        Builder { key, vertices: Vec::new(), indices: Vec::new(), welded: HashMap::new(), seen: HashSet::new() }
    }

    fn count(&self) -> usize {
        self.welded.len()
    }

    fn position(&self, i: usize) -> [f32; 3] {
        let v = &self.vertices[i * VERTEX_BYTES..];
        std::array::from_fn(|k| i16::from_le_bytes([v[k * 2], v[k * 2 + 1]]) as f32 * POS_SCALE)
    }

    /// The batch, its vertices in the order they are first used, and its levels' indices.
    fn finish(self) -> (Batch, Vec<u8>, [Vec<u16>; 4]) {
        let n = self.count();
        let near = meshopt::optimize_vertex_cache(&self.indices, n);
        let mut levels = [near, Vec::new(), Vec::new(), Vec::new()];
        if matches!(self.key.tier, Tier::Large | Tier::Medium | Tier::Small) && matches!(self.key.alpha, AlphaKind::Opaque | AlphaKind::Test) {
            self.simplify(&mut levels);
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
            uv_exp: k.uv_exp,
            center,
            radius,
            page: 0,
            lods: Default::default(),
        };
        (batch, vertices, levels)
    }

    /// Fills the levels past the first, each from the one before it that was kept. A level that
    /// saves under a seventh of the triangles stays empty.
    fn simplify(&self, levels: &mut [Vec<u32>; 4]) {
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
        for (l, error) in LOD_ERRORS.iter().enumerate().skip(1) {
            let relative = error / extent;
            let less = meshopt::simplify_with_attributes_and_locks_decoder(
                &from,
                &positions,
                &attributes,
                &[relative; 9],
                9 * 4,
                &vec![false; n],
                0,
                relative,
                meshopt::SimplifyOptions::None,
                None,
            );
            let less = shapes.keep_whole(&from, less, &positions, *error);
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
    const SEEN: f32 = 6.0;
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
    pub(crate) fn keep_whole(&self, from: &[u32], less: Vec<u32>, positions: &[[f32; 3]], error: f32) -> Vec<u32> {
        let (was, now) = (self.sizes(from, positions), self.sizes(&less, positions));
        let spoiled: HashSet<u32> = was
            .iter()
            .filter(|(shape, w)| {
                let long = (0..3).map(|k| w.hi[k] - w.lo[k]).fold(0.0, f32::max);
                long > Self::SEEN * error
                    && now.get(shape).is_none_or(|n| {
                        n.area < w.area * Self::SURFACE_LEFT || (0..3).any(|k| n.lo[k] - w.lo[k] > error * Self::SHORTER || w.hi[k] - n.hi[k] > error * Self::SHORTER)
                    })
            })
            .map(|(shape, _)| *shape)
            .collect();
        if spoiled.is_empty() {
            return less;
        }
        let of = |t: &[u32]| spoiled.contains(&self.of[t[0] as usize]);
        less.chunks_exact(3).filter(|t| !of(t)).chain(from.chunks_exact(3).filter(|t| of(t))).flatten().copied().collect()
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

/// Gathers shapes by [`Key`] into batches.
#[derive(Default)]
pub struct Batches {
    open: HashMap<Key, Builder>,
    done: Vec<Builder>,
    pub saved: Saved,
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

        if self.open.get(&key).is_some_and(|b| b.count() > 0 && b.count() + n > MAX_BATCH_VERTICES) {
            self.done.extend(self.open.remove(&key));
        }
        let b = self.open.entry(key).or_insert_with(|| Builder::new(key));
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
        cell.add_batches(self.done.into_iter().map(Builder::finish));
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
