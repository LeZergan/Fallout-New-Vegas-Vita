//! The player on foot: collision meshes of the cooked cells and interiors
//! (`nvv_cooked::collision`), streamed around the player, and a character made of three
//! spheres stacked into a capsule that walks, falls, jumps and slides along what it touches.
//! The landscape comes in as a height function (the cooked cells' heights). Pure Rust: runs
//! the same on the Vita and on the PC.

use glam::{Vec2, Vec3};
use nvv_cooked::collision::CollisionFile;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Side of the buckets triangles are sorted into.
const BUCKET: f32 = 256.0;

pub struct Mesh {
    tris: Vec<[Vec3; 3]>,
    /// Triangles from this index on are see-through (`CollisionFile::see_through`).
    solid: u32,
    /// Each triangle's Havok material code (`CollisionFile::materials`), or none.
    mats: Vec<u8>,
    /// The buckets that hold triangles, in order, where each one's begin in `items`
    /// (one more entry: the end), and the triangles, ascending in each bucket.
    keys: Vec<(i32, i32)>,
    starts: Vec<u32>,
    items: Vec<u32>,
    /// Beside each of `items`, the triangle's rough box in that bucket ([`Rough`]): most of a
    /// bucket is turned down by it without its triangles being read from all over the memory.
    /// A building's bucket holds thousands: a bullet's mark took 18 ms, a gatling laser's burst
    /// held the frames at 45 to 74 ms (the Vita, 2026-12-25).
    rough: Vec<u32>,
    /// The meshes' lowest height and the rough steps a unit up.
    rise: (f32, f32),
    /// The lowest and highest bucket along each axis.
    span: ((i32, i32), (i32, i32)),
}

/// The bucket a coordinate is in.
fn bucket_of(v: f32) -> i32 {
    (v / BUCKET).floor() as i32
}

/// A box in rough steps: 16 along each side of a bucket (4 bits a bound), 256 over the mesh's
/// height (8 bits). A bound is rounded down and held to the bucket on both sides of a
/// comparison, so two boxes that touch never look apart.
struct Rough {
    x: (u32, u32),
    y: (u32, u32),
    z: (u32, u32),
}

impl Rough {
    fn of(lo: Vec3, hi: Vec3, bucket: (i32, i32), rise: (f32, f32)) -> Rough {
        let flat = |v: f32, b: i32| ((v / BUCKET - b as f32) * 16.0).clamp(0.0, 15.0) as u32;
        let up = |v: f32| ((v - rise.0) * rise.1).clamp(0.0, 255.0) as u32;
        Rough { x: (flat(lo.x, bucket.0), flat(hi.x, bucket.0)), y: (flat(lo.y, bucket.1), flat(hi.y, bucket.1)), z: (up(lo.z), up(hi.z)) }
    }

    fn packed(&self) -> u32 {
        self.z.0 | self.z.1 << 8 | self.x.0 << 16 | self.x.1 << 20 | self.y.0 << 24 | self.y.1 << 28
    }

    /// Whether the packed box `p` may touch this one.
    #[inline(always)]
    fn near(&self, p: u32) -> bool {
        (p & 255) <= self.z.1 && (p >> 8 & 255) >= self.z.0 && (p >> 16 & 15) <= self.x.1 && (p >> 20 & 15) >= self.x.0 && (p >> 24 & 15) <= self.y.1 && p >> 28 >= self.y.0
    }
}

impl Mesh {
    pub fn from_file(f: &CollisionFile) -> Mesh {
        let o = Vec3::from(f.origin);
        let tris: Vec<[Vec3; 3]> = f.triangles.iter().map(|t| t.map(|p| Vec3::from(p) + o)).collect();
        let mut filed: Vec<((i32, i32), u32)> = Vec::with_capacity(tris.len() * 2);
        for (i, t) in tris.iter().enumerate() {
            let lo = t[0].min(t[1]).min(t[2]);
            let hi = t[0].max(t[1]).max(t[2]);
            let (x0, y0) = ((lo.x / BUCKET).floor() as i32, (lo.y / BUCKET).floor() as i32);
            let (x1, y1) = ((hi.x / BUCKET).floor() as i32, (hi.y / BUCKET).floor() as i32);
            if (x1 - x0) * (y1 - y0) > 4096 {
                continue; // a degenerate giant
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    filed.push(((x, y), i as u32));
                }
            }
        }
        let solid = tris.len().saturating_sub(f.see_through as usize) as u32;
        let mats = if f.materials.len() == tris.len() { f.materials.clone() } else { Vec::new() };
        filed.sort_unstable();
        let (mut keys, mut starts, mut items) = (Vec::new(), Vec::new(), Vec::with_capacity(filed.len()));
        let mut span = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
        let (low, high) = tris.iter().flatten().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.z), b.max(p.z)));
        let rise = (low, 256.0 / (high - low).max(1.0));
        let mut rough = Vec::with_capacity(filed.len());
        for (key, i) in filed {
            if keys.last() != Some(&key) {
                keys.push(key);
                starts.push(items.len() as u32);
                span = ((span.0 .0.min(key.0), span.0 .1.min(key.1)), (span.1 .0.max(key.0), span.1 .1.max(key.1)));
            }
            items.push(i);
            let t = &tris[i as usize];
            rough.push(Rough::of(t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]), key, rise).packed());
        }
        starts.push(items.len() as u32);
        keys.shrink_to_fit();
        starts.shrink_to_fit();
        Mesh { tris, solid, mats, keys, starts, items, rough, rise, span }
    }

    /// The triangles of a bucket.
    #[cfg(test)]
    fn bucket(&self, x: i32, y: i32) -> &[u32] {
        match self.keys.binary_search(&(x, y)) {
            Ok(k) => &self.items[self.starts[k] as usize..self.starts[k + 1] as usize],
            Err(_) => &[],
        }
    }

    /// The triangles of a bucket that may touch the box `lo`..`hi`, in the bucket's order.
    fn bucket_near(&self, bucket: (i32, i32), lo: Vec3, hi: Vec3) -> impl Iterator<Item = u32> + '_ {
        let of = self.keys.binary_search(&bucket).map_or(0..0, |k| self.starts[k] as usize..self.starts[k + 1] as usize);
        let want = Rough::of(lo, hi, bucket, self.rise);
        self.rough[of.clone()].iter().zip(&self.items[of]).filter(move |(p, _)| want.near(**p)).map(|(_, i)| *i)
    }

    /// The material code and distance of the solid triangle nearest `p`, within `reach`.
    fn nearest_material(&self, p: Vec3, reach: f32) -> Option<(f32, u8)> {
        if self.mats.is_empty() {
            return None;
        }
        let b = self.bucket_near((bucket_of(p.x), bucket_of(p.y)), p - Vec3::splat(reach + 1.0), p + Vec3::splat(reach + 1.0));
        let mut best: Option<(f32, u8)> = None;
        for i in b.filter(|&i| i < self.solid) {
            let t = self.tris[i as usize];
            let d = closest_on_triangle(p, t[0], t[1], t[2]).distance(p);
            if d <= reach && best.is_none_or(|x| d < x.0) {
                best = Some((d, self.mats[i as usize]));
            }
        }
        best
    }

    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// The solid triangles.
    pub fn triangles(&self) -> &[[Vec3; 3]] {
        &self.tris[..self.solid as usize]
    }

    /// Of these triangles alone, all solid (tests).
    pub fn from_triangles(tris: Vec<[Vec3; 3]>) -> Mesh {
        let solid = tris.len() as u32;
        Mesh { tris, solid, mats: Vec::new(), keys: Vec::new(), starts: vec![0], items: Vec::new(), rough: Vec::new(), rise: (0.0, 1.0), span: ((0, 0), (0, 0)) }
    }

    /// Each triangle whose buckets and box overlap the box, once, in the order of its first
    /// bucket; for `sight`, not the see-through ones. Stops when `found` says so (back: it
    /// did).
    ///
    /// The box is asked first and nothing is remembered of the ones seen: a set of them all
    /// was most of a sight line's 2.7 ms among the Strip's buildings (the Vita's log,
    /// 2026-12-22).
    fn any_near(&self, lo: Vec3, hi: Vec3, sight: bool, found: &mut impl FnMut(&[Vec3; 3]) -> bool) -> bool {
        let from = (bucket_of(lo.x), bucket_of(lo.y));
        let to = (bucket_of(hi.x).min(self.span.1 .0), bucket_of(hi.y).min(self.span.1 .1));
        for x in from.0.max(self.span.0 .0)..=to.0 {
            for y in from.1.max(self.span.0 .1)..=to.1 {
                for i in self.bucket_near((x, y), lo, hi) {
                    if sight && i >= self.solid {
                        break; // the see-through ones are the last
                    }
                    let t = &self.tris[i as usize];
                    if t[0].z.min(t[1].z).min(t[2].z) > hi.z || t[0].z.max(t[1].z).max(t[2].z) < lo.z {
                        continue;
                    }
                    let (tx, ty) = (t[0].x.min(t[1].x).min(t[2].x), t[0].y.min(t[1].y).min(t[2].y));
                    if tx > hi.x || ty > hi.y || t[0].x.max(t[1].x).max(t[2].x) < lo.x || t[0].y.max(t[1].y).max(t[2].y) < lo.y {
                        continue;
                    }
                    // Met in an earlier bucket of the box already.
                    if (x > from.0 && bucket_of(tx) < x) || (y > from.1 && bucket_of(ty) < y) {
                        continue;
                    }
                    if found(t) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Where the player is: outside (collision streamed per cell) or in one interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Exterior(u32),
    Interior(u32),
}

type Load = ((i32, i32), Option<Mesh>);

/// A way of this many units in one frame is no walk: somebody came here.
const CAME: f32 = 1000.0;
/// Not for ever: after as many seconds the player walks whatever came in.
const CAME_WAITS: u64 = 8;

/// Collision meshes around the player.
pub struct CollisionWorld {
    dir: PathBuf,
    space: Space,
    cells: HashMap<(i32, i32), Option<Arc<Mesh>>>,
    pending: HashSet<(i32, i32)>,
    again: nvv_cooked::again::Again<(i32, i32)>,
    tx: Sender<(u64, Load)>,
    rx: Receiver<(u64, Load)>,
    /// Bumped on every space change: loads for an old space are dropped.
    epoch: u64,
    /// Where the player was last, and since when all around them is waited for.
    last: Option<Vec3>,
    came: Option<std::time::Instant>,
    scratch: Vec<[Vec3; 3]>,
}

impl CollisionWorld {
    pub fn new(dir: &Path, space: Space) -> CollisionWorld {
        let (tx, rx) = channel();
        CollisionWorld { dir: dir.to_path_buf(), space, cells: HashMap::new(), pending: HashSet::new(), again: Default::default(), tx, rx, epoch: 0, last: None, came: None, scratch: Vec::new() }
    }

    pub fn space(&self) -> Space {
        self.space
    }

    /// Switches to another space (a door); its collision streams in from `update`.
    pub fn set_space(&mut self, space: Space) {
        if space != self.space {
            self.space = space;
            self.cells.clear();
            self.pending.clear();
            self.again.clear();
            self.epoch += 1;
            self.last = None;
        }
    }

    fn key(&self, p: Vec3) -> (i32, i32) {
        match self.space {
            Space::Exterior(_) => ((p.x / 4096.0).floor() as i32, (p.y / 4096.0).floor() as i32),
            Space::Interior(_) => (0, 0),
        }
    }

    fn file(&self, g: (i32, i32)) -> PathBuf {
        match self.space {
            Space::Exterior(w) => nvv_cooked::collision::cell_path(&self.dir, w, g),
            Space::Interior(cell) => nvv_cooked::collision::interior_path(&self.dir, cell),
        }
    }

    /// Whether the collision where `p` stands is in (or known to be empty); of somebody who
    /// has just come here, that of the squares around it as well: a street or a floor belongs to
    /// the square its middle is on, and the one next to it had the player fall through it onto
    /// the land below (the Strip, device run r18m4). On foot these are in long before.
    pub fn ready(&self, p: Vec3) -> bool {
        self.came.is_none() && self.cells.contains_key(&self.key(p))
    }

    /// Asks for the cells around `p` (3 × 3 outside, the interior inside) and takes in the
    /// ones read since; frees the far ones. `spawn` runs a job on a worker.
    pub fn update(&mut self, p: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        let now = std::time::Instant::now();
        while let Ok((epoch, (g, mesh))) = self.rx.try_recv() {
            if epoch == self.epoch {
                self.pending.remove(&g);
                if mesh.is_none() && nvv_cooked::worldpak::holds(&self.dir, &self.file(g)) && self.again.failed(g, now) {
                    continue;
                }
                self.again.done(&g);
                self.cells.insert(g, mesh.map(Arc::new));
            }
        }
        let c = self.key(p);
        let reach = if matches!(self.space, Space::Exterior(_)) { 1 } else { 0 };
        if self.last.replace(p).is_none_or(|l| (l - p).truncate().length() > CAME) {
            self.came = Some(now);
        }
        let around = |cells: &HashMap<_, _>| (-reach..=reach).all(|y| (-reach..=reach).all(|x| cells.contains_key(&(c.0 + x, c.1 + y))));
        if self.came.is_some_and(|t| around(&self.cells) || now.duration_since(t).as_secs() >= CAME_WAITS) {
            self.came = None;
        }
        self.cells.retain(|g, _| (g.0 - c.0).abs() <= reach + 1 && (g.1 - c.1).abs() <= reach + 1);
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let g = (c.0 + dx, c.1 + dy);
                if self.cells.contains_key(&g) || self.pending.contains(&g) || self.again.waits(&g, now) {
                    continue;
                }
                self.pending.insert(g);
                let path = self.file(g);
                let (dir, tx, epoch) = (self.dir.clone(), self.tx.clone(), self.epoch);
                spawn(Box::new(move || {
                    let mesh = nvv_cooked::worldpak::shared(&dir, &path).and_then(|b| CollisionFile::from_bytes(&b).ok()).map(|f| Mesh::from_file(&f));
                    let _ = tx.send((epoch, (g, mesh)));
                }));
            }
        }
    }

    /// The meshes loaded (the local map's; to be asked on another thread: [`triangles_along`]).
    pub fn meshes(&self) -> Vec<Arc<Mesh>> {
        self.cells.values().flatten().cloned().collect()
    }

    /// Triangles loaded, for the log.
    pub fn triangle_count(&self) -> usize {
        self.cells.values().flatten().map(|m| m.triangle_count()).sum()
    }

    /// Whether the segment from `a` to `b` crosses no loaded collision triangle (a line of
    /// sight; the landscape is not in the collision and is left to the caller).
    ///
    /// Walked in pieces of a bucket's length, each against the triangles of its own box,
    /// until one is blocked: the box of a whole long diagonal took in most of a town
    /// (Goodsprings: 6 ms a ray at 500 MHz, device log 2026-12-02).
    pub fn segment_clear(&mut self, a: Vec3, b: Vec3) -> bool {
        self.clear_of(a, b, false)
    }

    /// [`Self::segment_clear`] for a shot or a look: through the see-through triangles
    /// (chain-link fences, grating), as Havok's TRANSPARENT_SMALL layer lets them by.
    pub fn sight_clear(&mut self, a: Vec3, b: Vec3) -> bool {
        self.clear_of(a, b, true)
    }

    /// [`Self::segment_first`] for a shot: through the see-through triangles.
    pub fn sight_first(&mut self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        self.first_of(a, b, true)
    }

    /// [`Self::clearance_fraction`] of a sight ray (radius zero): through the see-through
    /// triangles.
    pub fn sight_fraction(&mut self, a: Vec3, b: Vec3, extra: &[[Vec3; 3]]) -> f32 {
        self.fraction_of(a, b, 0.0, extra, true)
    }

    fn clear_of(&mut self, a: Vec3, b: Vec3, sight: bool) -> bool {
        let d = b - a;
        let steps = (d.length() / BUCKET).ceil().max(1.0) as usize;
        !(0..steps).any(|k| {
            let (p, q) = (a + d * (k as f32 / steps as f32), a + d * ((k + 1) as f32 / steps as f32));
            let (lo, hi) = (p.min(q) - Vec3::splat(1.0), p.max(q) + Vec3::splat(1.0));
            self.cells.values().flatten().any(|m| m.any_near(lo, hi, sight, &mut |t| segment_hits(a, d, t)))
        })
    }

    /// Where the segment from `a` to `b` first crosses a loaded collision triangle: the
    /// fraction of the way (0 to 1) and the triangle's unit normal turned against the
    /// segment (a projectile's bounce, a blast's surface). The landscape is the caller's.
    pub fn segment_first(&mut self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        self.first_of(a, b, false)
    }

    fn first_of(&mut self, a: Vec3, b: Vec3, sight: bool) -> Option<(f32, Vec3)> {
        let tris = self.gather_for(a.min(b) - Vec3::splat(1.0), a.max(b) + Vec3::splat(1.0), sight);
        let d = b - a;
        let mut best: Option<(f32, Vec3)> = None;
        for t in &tris {
            if let Some(k) = segment_at(a, d, t) {
                if best.is_none_or(|x| k < x.0) {
                    let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Z);
                    best = Some((k, if n.dot(d) > 0.0 { -n } else { n }));
                }
            }
        }
        self.scratch = tris;
        best
    }

    /// First obstruction along the centre line or the edges of the camera's clearance.
    /// A radius of zero is a sight ray. Extra solids are the moving objects near the player.
    pub fn clearance_fraction(&mut self, a: Vec3, b: Vec3, radius: f32, extra: &[[Vec3; 3]]) -> f32 {
        self.fraction_of(a, b, radius, extra, false)
    }

    fn fraction_of(&mut self, a: Vec3, b: Vec3, radius: f32, extra: &[[Vec3; 3]], sight: bool) -> f32 {
        let pad = Vec3::splat(radius.max(1.0));
        let d = b - a;
        let side = d.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = side.cross(d).normalize_or(Vec3::Z);
        let offsets = [Vec3::ZERO, side * radius, -side * radius, up * radius, -up * radius];
        let rays = if radius > 0.0 { &offsets[..] } else { &offsets[..1] };
        let mut first = 1.0f32;
        let mut meet = |t: &[Vec3; 3]| {
            for &offset in rays {
                if let Some(at) = segment_at(a, d + offset, t) {
                    first = first.min(at);
                }
            }
            first
        };
        for t in extra {
            meet(t);
        }
        // In pieces of a bucket's length, as `clear_of`, up to the one it is stopped in.
        let steps = (d.length() / BUCKET).ceil().max(1.0) as usize;
        let mut stop = 1.0;
        for k in 0..steps {
            let (from, to) = (k as f32 / steps as f32, (k + 1) as f32 / steps as f32);
            if stop < from {
                break;
            }
            let (p, q) = (a + d * from, a + d * to);
            for m in self.cells.values().flatten() {
                m.any_near(p.min(q) - pad, p.max(q) + pad, sight, &mut |t| {
                    stop = meet(t);
                    false
                });
            }
        }
        first
    }

    /// The loaded collision triangles touching the box `lo`..`hi` (the ground a ragdoll
    /// falls on; the landscape is not among them).
    pub fn triangles_in(&mut self, lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
        let t = self.gather(lo, hi);
        let out = t.clone();
        self.scratch = t;
        out
    }

    /// The triangles `keep` takes of those whose boxes meet any of `boxes`, each once: what lies
    /// along a slanted line, where one box round it all takes in most of a town.
    pub fn triangles_along(&self, boxes: &[(Vec3, Vec3)], keep: impl Fn(&[Vec3; 3]) -> bool) -> Vec<[Vec3; 3]> {
        triangles_along(&self.meshes(), boxes, keep)
    }

    /// The Havok material code of the loaded solid surface nearest `p` within `reach` (what
    /// a shot struck there), none in an older cook's collision or off the collision (the
    /// landscape, the caller's).
    pub fn material_at(&self, p: Vec3, reach: f32) -> Option<u8> {
        self.cells.values().flatten().filter_map(|m| m.nearest_material(p, reach)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
    }

    fn gather(&mut self, lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
        self.gather_for(lo, hi, false)
    }

    fn gather_for(&mut self, lo: Vec3, hi: Vec3, sight: bool) -> Vec<[Vec3; 3]> {
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        for m in self.cells.values().flatten() {
            m.any_near(lo, hi, sight, &mut |t| {
                out.push(*t);
                false
            });
        }
        out
    }
}

/// [`CollisionWorld::triangles_along`] of these meshes.
pub fn triangles_along(meshes: &[Arc<Mesh>], boxes: &[(Vec3, Vec3)], keep: impl Fn(&[Vec3; 3]) -> bool) -> Vec<[Vec3; 3]> {
    let mut out = Vec::new();
    for m in meshes {
        for (k, &(lo, hi)) in boxes.iter().enumerate() {
            m.any_near(lo, hi, false, &mut |t| {
                let (a, b) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
                if !boxes[..k].iter().any(|&(l, h)| a.cmple(h).all() && b.cmpge(l).all()) && keep(t) {
                    out.push(*t);
                }
                false
            });
        }
    }
    out
}

/// Where along the segment `a`..`a + d` (0 to 1) it crosses triangle `t`, if it does
/// (Möller–Trumbore, both faces).
fn segment_at(a: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / det;
    let s = a - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let k = e2.dot(q) * inv;
    (0.0..=1.0).contains(&k).then_some(k)
}

/// Whether the segment `a`..`a + d` crosses triangle `t` (Möller–Trumbore, both faces).
fn segment_hits(a: Vec3, d: Vec3, t: &[Vec3; 3]) -> bool {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return false;
    }
    let inv = 1.0 / det;
    let s = a - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let k = e2.dot(q) * inv;
    (0.0..=1.0).contains(&k)
}

/// The closest point of a triangle to `p` [documented: Ericson, Real-Time Collision
/// Detection, 5.1.5].
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// The player's body.
#[derive(Clone, Copy, Debug)]
pub struct Character {
    /// Feet.
    pub pos: Vec3,
    pub vel: Vec3,
    pub on_ground: bool,
    pub swimming: bool,
    /// Seconds in the air without falling.
    hung: f32,
    /// Seconds off the ground.
    air: f32,
    /// Which way the edge it touched last step sends it.
    slip: Vec2,
    step_lift: StepLift,
    /// It stands on an edge without a top (a threshold's lip, the trim of a wall), stepped onto
    /// from a floor at this height: no edge more than a step above that floor is stepped onto,
    /// so a wall's trims are no ladder.
    perch: Option<f32>,
}

/// Water depths from NVForever's character controller. The separate wading threshold
/// lets a swimmer put their feet down on a bank without immediately starting to swim again.
const SWIM_DEPTH: f32 = 100.0;
const WADE_DEPTH: f32 = 115.0;
const FLOAT_DEPTH: f32 = 102.5;
const SINK_SPEED: f32 = 12.1;
pub const SWIM_SPEED: f32 = 339.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct SwimInput {
    /// Requested velocity with the view's pitch applied, in world units per second.
    pub velocity: Vec3,
    /// Held jump brings the swimmer to the surface.
    pub ascend: bool,
}

/// The rendered height over a step. Adapted from NVForever's three-stage StepLift.
/// Collision, interaction rays and footstep distances still use the physical position.
#[derive(Clone, Copy, Debug, Default)]
struct StepLift {
    stages: [f32; 3],
    slope_speed: f32,
}

impl StepLift {
    fn update(&mut self, delta: Vec3, grounded: bool, dt: f32) {
        if delta.z.abs() > 48.0 || !grounded {
            *self = Self::default();
            return;
        }
        let horizontal = delta.truncate().length();
        let expected = self.slope_speed * dt;
        for stage in &mut self.stages {
            *stage = (*stage - (delta.z - expected)).clamp(-48.0, 48.0);
        }
        let u = (22.0 * horizontal / dt / 250.0).clamp(10.0, 22.0) * dt;
        let decay = (-u).exp();
        let [a, b, c] = self.stages;
        self.stages = [a * decay, (b + u * a) * decay, (c + u * b + u * u * 0.5 * a) * decay];
        let limit = horizontal * 0.4;
        let sample = delta.z.clamp(expected - limit, expected + limit) / dt;
        let bound = 2.0 * horizontal / dt;
        self.slope_speed = (self.slope_speed + (sample - self.slope_speed) * (dt / 0.2).min(1.0)).clamp(-bound, bound);
    }
}

/// Sizes and speeds (game units, seconds).
pub const RADIUS: f32 = 20.0;
pub const HEIGHT: f32 = 128.0;
pub const EYE: f32 = 118.0;
/// Running forward, game units a second: 344 measured in the game (a level-1 character,
/// Speed Mult 100) [observed by NVForever, engine/nvf-play/src/player.rs `MoveSpeeds`].
pub const RUN_SPEED: f32 = 344.0;
/// Backwards and crouched, shares of the speed: 272.8 and 197.7 against 344 measured in the
/// game [observed by NVForever, player.rs `BACK_SPEED_FRACTION`, `SNEAK_SPEED_FRACTION`].
pub const BACK_FRACTION: f32 = 272.8 / 344.0;
pub const SNEAK_FRACTION: f32 = 197.7 / 344.0;
/// 9.8 m/s² at ~70 game units a metre.
pub const GRAVITY: f32 = 686.0;
/// Take-off speed for a ~64-unit jump.
pub const JUMP_SPEED: f32 = 296.0;
/// Down slopes and steps up to this are followed without leaving the ground.
pub const SNAP: f32 = 24.0;
/// Obstacles up to this high are stepped onto (stairs, porches, kerbs).
pub const STEP_UP: f32 = 30.0;
/// A touch that lifts more than this (z) holds the foot: an edge under it, or ground.
const GROUND_NZ: f32 = 0.65;
/// Faces rising more than this are ground; steeper ones are walls: the original's player
/// walked up banks of 45.4 degrees and not of 49.3; 47 between them
/// [NVForever fnv-phys character.rs `PLAYER_MAX_SLOPE_DEG`, physics.md §6.6].
const FACE_NZ: f32 = 0.682;
/// How far over a low obstacle's edge the foot is set when it is stepped onto: at least this,
/// however slowly or slantwise it is walked against. A frame's own way at a slow walk (5
/// units) left the round foot on the edge's side, and a kerb held the player.
const STEP_REACH: f32 = 9.0;
/// Where a step's top is looked for ahead of the foot's middle, and how far under and over the
/// foot it may lie [NVForever fnv-phys character.rs `STEP_PROBE`, `on_top`].
const TOP_AHEAD: f32 = 19.0;
const TOP_BELOW: f32 = 4.0;
const TOP_ABOVE: f32 = 9.0;
/// Coming down on an edge, it has to be this much below the foot to be stood on.
const LANDING_NZ: f32 = 0.85;
/// How far a contact with a sheer face's top edge moves the capsule off it each time.
const SLIP: f32 = 1.5;
/// Hanging in the air this long without falling (wedged between edges, nowhere to slip to),
/// what holds the capsule is ground after all, so that it can walk and jump out.
const HUNG_SECONDS: f32 = 0.4;
/// Off the ground no longer than this is a hop up a stair or over a kerb, not a fall.
const HOP_SECONDS: f32 = 0.2;

/// The capsule's spheres, as heights of their centres above the feet.
pub const SPHERES: [f32; 3] = [RADIUS, HEIGHT * 0.5, HEIGHT - RADIUS];

/// The 12 triangles of a box about `centre` whose half sizes lie along `axes` (each axis
/// scaled by its half size): a loose object the player walks against.
pub fn box_triangles(centre: Vec3, axes: [Vec3; 3], out: &mut Vec<[Vec3; 3]>) {
    let corner = |sx: f32, sy: f32, sz: f32| centre + axes[0] * sx + axes[1] * sy + axes[2] * sz;
    // Each face as its four corners, in order round it.
    for k in 0..3 {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        for side in [-1.0f32, 1.0] {
            let mut q = [Vec3::ZERO; 4];
            for (n, (u, w)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
                let mut c = [0.0f32; 3];
                c[k] = side;
                c[a] = u;
                c[b] = w;
                q[n] = corner(c[0], c[1], c[2]);
            }
            out.push([q[0], q[1], q[2]]);
            out.push([q[0], q[2], q[3]]);
        }
    }
}

/// The point of a box (as [`box_triangles`] takes it) nearest `p`.
pub fn box_closest(p: Vec3, centre: Vec3, axes: [Vec3; 3]) -> Vec3 {
    let d = p - centre;
    let mut q = centre;
    for a in axes {
        let len2 = a.length_squared();
        if len2 < 1e-8 {
            continue;
        }
        // Along this axis, in units of its half size, held within the box.
        let t = (d.dot(a) / len2).clamp(-1.0, 1.0);
        q += a * t;
    }
    q
}

/// Pushes the capsule out of the triangles: ground faces lift it (and stop its fall), walls
/// and steep faces push it only sideways or down, taking the velocity into them away.
/// Returns the contacts.
///
/// `landing`: in the air. A capsule touching the edge of a sheer face, or the rim of a ledge
/// narrower than its foot, is then not standing on it: it slips off, the way given here. Before, any edge brushed
/// in a jump was a floor, so the player could stay up on the trim of a wall (2026-12-24).
fn resolve(pos: &mut Vec3, tris: &[[Vec3; 3]], vel: &mut Vec3, on_ground: &mut bool, landing: Option<&mut Vec2>) -> u32 {
    let mut contacts = 0;
    let mut perch = Vec2::ZERO;
    let mut edges: Vec<usize> = Vec::new();
    for _ in 0..3 {
        let mut pushed = false;
        for z in SPHERES {
            // An edge that would stop it is asked again after all the faces: one between two
            // faces of the same slope is out of reach once the face is stood on. Asked in the
            // list's order, it was a wall in the middle of a boulder: it pushed aside, and was
            // stepped onto like a kerb.
            edges.clear();
            let mut k = 0;
            while k < tris.len() + edges.len() {
                let first = k < tris.len();
                let i = if first { k } else { edges[k - tris.len()] };
                let t = &tris[i];
                k += 1;
                let c = *pos + Vec3::new(0.0, 0.0, z);
                let q = closest_on_triangle(c, t[0], t[1], t[2]);
                let d = c - q;
                let dist = d.length();
                if dist >= RADIUS || dist < 1e-4 {
                    continue;
                }
                let n = d / dist;
                if first && n.z > 0.0 && n.z <= GROUND_NZ {
                    let face = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
                    if n.dot(face).abs() <= 0.98 || face.z.abs() >= FACE_NZ {
                        edges.push(i);
                        continue;
                    }
                }
                contacts += 1;
                pushed = true;
                let steep = || {
                    let face = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
                    face.z.abs() < FACE_NZ && n.dot(face).abs() > 0.98
                };
                // (Only near the limit can a face be too steep and its touch not.)
                let ground = n.z > GROUND_NZ && !(n.z < FACE_NZ + 0.05 && steep());
                if ground && landing.is_some() {
                    let face = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
                    let stands = face.z.abs() > GROUND_NZ && (n.z > LANDING_NZ || n.dot(face).abs() > 0.98);
                    if !stands {
                        // Held up, but on its way off it (between two such edges: neither way).
                        *pos += n * (RADIUS - dist);
                        vel.z = vel.z.max(0.0);
                        let out = n.truncate();
                        perch += if out.length_squared() > 1e-4 { out.normalize() } else { face.truncate().normalize_or_zero() };
                        continue;
                    }
                }
                if ground {
                    // Ground lifts, and pushes nowhere [NVForever fnv-phys character.rs, physics.md
                    // §6: the support is straight down]. Pushed out along the touch, what gravity
                    // pressed in each frame came out a step downhill (10 to 17 units a second on a
                    // boulder at 30 and 20 frames a second), and a slope that can be walked
                    // stopped the walk like a kerb, which then was stepped onto, nine units on.
                    pos.z += (RADIUS - dist) / n.z;
                    *on_ground = true;
                    vel.z = vel.z.max(0.0);
                } else {
                    let mut corr = n * (RADIUS - dist);
                    corr.z = corr.z.min(0.0);
                    *pos += corr;
                    let into = vel.dot(n);
                    if into < 0.0 {
                        // A steep face slows a fall along it, but running at one is no lift: the
                        // push forward turned upwards carried the player up walls, and from the
                        // ground flung them off a boulder's edge.
                        let falling = (vel.z * n.z).min(0.0);
                        vel.x -= n.x * into;
                        vel.y -= n.y * into;
                        vel.z -= n.z * if n.z > 0.0 { falling } else { into };
                    }
                }
            }
        }
        if !pushed {
            break;
        }
    }
    if let Some(slip) = landing {
        *slip = if *on_ground { Vec2::ZERO } else { perch.normalize_or_zero() };
        *pos += (*slip * SLIP).extend(0.0);
    }
    contacts
}

/// Whether the capsule at `pos` overlaps any triangle.
fn penetrates(pos: Vec3, tris: &[[Vec3; 3]]) -> bool {
    SPHERES.iter().any(|&z| {
        let c = pos + Vec3::new(0.0, 0.0, z);
        tris.iter().any(|t| (c - closest_on_triangle(c, t[0], t[1], t[2])).length_squared() < (RADIUS - 0.5).powi(2))
    })
}

/// Probe a short drop, stopping at the first support the capsule can stand on.
fn support_below(from: Vec3, drop: f32, tris: &[[Vec3; 3]], terrain: &dyn Fn(f32, f32) -> Option<f32>) -> Option<Vec3> {
    let probes = (drop / 6.0).ceil() as u32;
    for k in 1..=probes {
        let mut feet = from - Vec3::Z * (drop * k as f32 / probes as f32);
        let mut grounded = false;
        let mut velocity = Vec3::ZERO;
        resolve(&mut feet, tris, &mut velocity, &mut grounded, None);
        if let Some(z) = terrain(feet.x, feet.y).filter(|&z| z <= from.z && feet.z <= z) {
            feet.z = z;
            grounded = true;
        }
        if grounded && feet.z <= from.z + 0.5 && !penetrates(feet, tris) {
            return Some(feet);
        }
    }
    None
}

/// Whether there is a floor to stand on under the foot at `feet`, or just ahead of it (`dir`):
/// a face no steeper than the ground, or the land.
fn has_top(feet: Vec3, dir: Vec2, tris: &[[Vec3; 3]], terrain: &dyn Fn(f32, f32) -> Option<f32>) -> bool {
    [Vec2::ZERO, dir * TOP_AHEAD].into_iter().any(|by| {
        let at = feet + by.extend(0.0);
        if terrain(at.x, at.y).is_some_and(|z| z > feet.z - TOP_BELOW && z < feet.z + TOP_ABOVE) {
            return true;
        }
        let from = at + Vec3::Z * TOP_ABOVE;
        tris.iter().any(|t| {
            (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero().z.abs() >= FACE_NZ && segment_hits(from, Vec3::Z * -(TOP_ABOVE + TOP_BELOW), t)
        })
    })
}

/// What one step did (for the log).
#[derive(Clone, Copy, Debug, Default)]
pub struct StepInfo {
    pub contacts: u32,
    pub triangles: u32,
    /// The step had pushed the capsule into a wall (walls closer than its radius on both
    /// sides, where it was not before) and was undone: from here, to there.
    pub walled: Option<(Vec3, Vec3)>,
}

/// Whether the capsule at `feet` stands inside a wall: `tris` closer than its radius on
/// both sides along x or along y, at its middle. The cooked walls are hollow slabs with no
/// floor inside; a capsule pushed into one falls through (Doc Mitchell's house, 2026-12-02).
fn walled_in(feet: Vec3, tris: &[[Vec3; 3]]) -> bool {
    let c = feet + Vec3::Z * (HEIGHT * 0.5);
    let r = RADIUS + 1.0;
    let shut = |d: Vec3| tris.iter().any(|t| segment_hits(c, d * r, t));
    (shut(Vec3::X) && shut(-Vec3::X)) || (shut(Vec3::Y) && shut(-Vec3::Y))
}

impl Character {
    pub fn new(feet: Vec3) -> Character {
        Character { pos: feet, vel: Vec3::ZERO, on_ground: false, swimming: false, step_lift: StepLift::default(), hung: 0.0, air: 0.0, slip: Vec2::ZERO, perch: None }
    }

    pub fn eye(&self) -> Vec3 {
        self.pos + Vec3::new(0.0, 0.0, EYE)
    }

    pub fn draw_offset(&self) -> Vec3 {
        Vec3::Z * self.step_lift.stages[2]
    }

    /// Somebody pushes it aside along the floor by `by`: as far as the walls (and `extra`) let
    /// it, never up or into one. Set there without asking, a crowd pressed the player into a
    /// wall, and the wall then pressed them out upwards.
    pub fn shove(&mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]], by: Vec2) {
        let from = self.pos;
        let steps = (by.length() / (RADIUS * 0.5)).ceil().clamp(1.0, 8.0);
        let round = Vec3::new(RADIUS + 2.0, RADIUS + 2.0, 0.0);
        let to = from + by.extend(0.0);
        let (lo, hi) = (from.min(to) - round, from.max(to) + round + Vec3::Z * HEIGHT);
        let mut tris = world.gather(lo, hi);
        tris.extend(extra.iter().filter(|t| t[0].min(t[1]).min(t[2]).cmple(hi).all() && t[0].max(t[1]).max(t[2]).cmpge(lo).all()));
        let stood_in = penetrates(from, &tris);
        for _ in 0..steps as usize {
            let start = self.pos;
            let mut p = start + (by / steps).extend(0.0);
            resolve(&mut p, &tris, &mut Vec3::ZERO, &mut false, None);
            // (The floor it stands on lifts nothing: only the way along it counts.)
            p.z = start.z;
            if !stood_in && penetrates(p + Vec3::Z * 1.0, &tris) || (p - start).truncate().dot(by) <= 0.0 {
                break;
            }
            self.pos = p;
        }
        if walled_in(self.pos, &tris) && !walled_in(from, &tris) {
            self.pos = from;
        }
        world.scratch = tris;
    }

    /// Moves for `dt` seconds wanting horizontal velocity `want` (game units a second) and a
    /// jump. `ground(x, y)` gives the landscape's height where it is known. Without the
    /// collision or the ground where it stands loaded, it does not fall.
    pub fn step(&mut self, world: &mut CollisionWorld, ground: &dyn Fn(f32, f32) -> Option<f32>, want: Vec2, jump: bool, dt: f32) -> StepInfo {
        self.step_among(world, &[], ground, want, jump, dt)
    }

    /// [`Character::step`] with `extra` triangles that stand in the way as well (the boxes
    /// of the loose objects near the player: barrels, crates).
    pub fn step_among(&mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]], ground: &dyn Fn(f32, f32) -> Option<f32>, want: Vec2, jump: bool, dt: f32) -> StepInfo {
        self.step_with_water(world, extra, ground, &|_, _| None, want, jump, SwimInput::default(), dt)
    }

    /// Uses the same collision geometry on land and in water. The water query is independent
    /// of the floor: a flooded cell can contain both deep pools and dry ground.
    #[allow(clippy::too_many_arguments)]
    pub fn step_with_water(
        &mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]],
        ground: &dyn Fn(f32, f32) -> Option<f32>, water: &dyn Fn(f32, f32) -> Option<f32>,
        want: Vec2, jump: bool, swim: SwimInput, dt: f32,
    ) -> StepInfo {
        let mut info = StepInfo::default();
        if dt <= 0.0 {
            return info;
        }
        let dt = dt.min(0.1);
        let before = self.pos;
        let interior = matches!(world.space, Space::Interior(_));
        let terrain = |x: f32, y: f32| if interior { None } else { ground(x, y) };
        let loaded = world.ready(self.pos) && (interior || terrain(self.pos.x, self.pos.y).is_some());
        if !loaded {
            self.step_lift = StepLift::default();
            self.vel = if self.swimming { Vec3::ZERO } else { want.extend(0.0) };
            self.pos += self.vel * dt;
            return info;
        }
        let surface = water(self.pos.x, self.pos.y);
        let depth = surface.map_or(f32::NEG_INFINITY, |z| z - self.pos.z);
        let swim_here = if self.on_ground { depth >= WADE_DEPTH } else { self.swimming || depth >= SWIM_DEPTH };
        self.swimming = surface.is_some() && swim_here;
        // Shallower than it floats (sinking back, or lifted by the bank), a jump leaves the
        // water at twice the land jump's height; at its floating height it does nothing
        // [NVForever fnv-phys character.rs `plan_sweeps`; physics.md §6.6, observed].
        let leaps = self.swimming && jump && surface.is_some_and(|z| self.pos.z > z - FLOAT_DEPTH + 0.01);
        self.swimming &= !leaps;
        if let Some(surface) = surface.filter(|_| self.swimming) {
            let to_float = surface - FLOAT_DEPTH - self.pos.z;
            self.vel = swim.velocity;
            if swim.ascend {
                self.vel.z = self.vel.z.max(120.0);
            }
            if self.vel.z > 0.0 {
                self.vel.z = self.vel.z.min(to_float.max(0.0) / dt);
            }
            if self.vel.z >= 0.0 && to_float < 0.0 {
                self.vel.z = (to_float / dt).max(-SINK_SPEED);
            }
        } else {
            self.vel.x = want.x;
            self.vel.y = want.y;
            if leaps || self.on_ground && jump {
                self.vel.z = JUMP_SPEED * if leaps { std::f32::consts::SQRT_2 } else { 1.0 };
                self.on_ground = false;
            }
            self.vel.z -= GRAVITY * dt;
        }
        let was_on_ground = self.on_ground && !self.swimming;
        let landing = !was_on_ground && !self.swimming && self.air > HOP_SECONDS && self.hung < HUNG_SECONDS;
        // Slipping off an edge, it cannot be steered back onto it.
        if landing {
            let back = self.vel.truncate().dot(self.slip).min(0.0);
            self.vel -= (self.slip * back).extend(0.0);
        }
        let (mut slip, mut slid) = (Vec2::ZERO, Vec2::ZERO);
        let travel = self.vel * dt;
        let steps = ((travel.length() / (RADIUS * 0.5)).ceil() as usize).clamp(1, 16);
        // Triangles around the whole move.
        let lo = self.pos.min(self.pos + travel) - Vec3::new(RADIUS + 8.0, RADIUS + 8.0, SNAP + 8.0);
        let hi = self.pos.max(self.pos + travel) + Vec3::new(RADIUS + 8.0, RADIUS + 8.0, HEIGHT + STEP_UP + 8.0);
        let mut tris = world.gather(lo, hi);
        tris.extend(extra.iter().filter(|t| {
            let (a, b) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
            a.cmple(hi).all() && b.cmpge(lo).all()
        }));
        info.triangles = tris.len() as u32;
        self.on_ground = false;
        let hstep = Vec3::new(travel.x, travel.y, 0.0) / steps as f32;
        let vstep = travel.z / steps as f32;
        for _ in 0..steps {
            // Across: walls and steep faces stop it; a low obstacle is stepped onto.
            let start = self.pos;
            let mut p = start + hstep;
            if self.swimming && terrain(p.x, p.y).is_some_and(|z| z - start.z > STEP_UP) {
                p = start;
            }
            let mut v = self.vel;
            info.contacts += resolve(&mut p, &tris, &mut v, &mut self.on_ground, landing.then_some(&mut slip));
            let along = (p - start).dot(hstep);
            if was_on_ground && hstep.length_squared() > 0.01 && along < 0.9 * hstep.length_squared() {
                // Against what stopped it, whichever way it was walked at.
                let into = (start + hstep - p).truncate().normalize_or(hstep.truncate().normalize());
                let ahead = hstep + (into * (STEP_REACH - hstep.truncate().dot(into)).max(0.0)).extend(0.0);
                let raised = start + Vec3::Z * STEP_UP;
                let across = raised + ahead;
                // (A wall goes on up: told by the first question.)
                let clear = !penetrates(across, &tris) && (1..=3).all(|i| !penetrates(start.lerp(raised, i as f32 / 3.0), &tris));
                if clear {
                    if let Some(top) = support_below(across, STEP_UP, &tris, &terrain) {
                        let floor = has_top(top, into, &tris, &terrain);
                        let base = self.perch.unwrap_or(start.z);
                        if top.z > start.z + 0.5 && (top - start).dot(hstep) > along && (floor || top.z <= base + STEP_UP) {
                            p = top;
                            v = self.vel;
                            self.on_ground = true;
                            self.perch = if floor { None } else { Some(base) };
                        }
                    }
                }
            }
            self.pos = p;
            self.vel = v;
            // Down (or up): ground holds it, steep faces let it slide.
            self.pos.z += vstep;
            info.contacts += resolve(&mut self.pos, &tris, &mut self.vel, &mut self.on_ground, landing.then_some(&mut slip));
            slid = if slip == Vec2::ZERO { slid } else { slip };
            if let Some(h) = terrain(self.pos.x, self.pos.y) {
                if self.pos.z <= h {
                    self.pos.z = h;
                    self.on_ground = true;
                    self.vel.z = self.vel.z.max(0.0);
                }
            }
        }
        // Stay on the ground going down slopes and small steps.
        if was_on_ground && !self.on_ground && self.vel.z <= 0.0 {
            if let Some(feet) = support_below(self.pos, SNAP, &tris, &terrain) {
                self.pos = feet;
                self.on_ground = true;
                self.vel.z = 0.0;
            }
        }
        if self.perch.is_some() && (self.swimming || self.on_ground && has_top(self.pos, Vec2::ZERO, &tris, &terrain)) {
            self.perch = None;
        }
        let depth = water(self.pos.x, self.pos.y).map(|z| z - self.pos.z);
        self.swimming = depth.is_some_and(|depth| {
            if self.on_ground { depth >= WADE_DEPTH } else { self.swimming || depth >= SWIM_DEPTH }
        });
        // Pushed into a wall (by something moving into it: the walls cannot be walked into)?
        // Back where it was, before it falls through the hollow inside.
        if self.pos != before && walled_in(self.pos, &tris) && !walled_in(before, &tris) {
            info.walled = Some((before, self.pos));
            self.pos = before;
            self.vel = Vec3::new(0.0, 0.0, self.vel.z.max(0.0));
            self.on_ground = was_on_ground;
        }
        // Until it lands: a push back at the edge each other frame kept it hanging there.
        self.slip = if self.on_ground || self.swimming { Vec2::ZERO } else if slid != Vec2::ZERO { slid } else { self.slip };
        let still = !self.on_ground && !self.swimming && (self.pos.z - before.z).abs() < 0.5;
        self.air = if self.on_ground || self.swimming { 0.0 } else { self.air + dt };
        self.hung = if still { self.hung + dt } else { 0.0 };
        self.step_lift.update(self.pos - before, !self.swimming && was_on_ground && self.on_ground, dt);
        world.scratch = tris;
        info
    }
}

#[cfg(test)]
mod tests {
    /// Come to a place, the player waits for all the squares around it; on foot for the one
    /// they are on.
    #[test]
    fn who_came_here_stands_when_all_around_is_in() {
        use std::cell::RefCell;
        let jobs: RefCell<Vec<Box<dyn FnOnce() + Send>>> = RefCell::default();
        let mut w = CollisionWorld::new(Path::new("no such folder"), Space::Exterior(1));
        let ask = |w: &mut CollisionWorld, p: Vec3| w.update(p, &|j| jobs.borrow_mut().push(j));
        let at = Vec3::new(100.0, 100.0, 0.0);
        ask(&mut w, at);
        assert_eq!(jobs.borrow().len(), 9);
        // (The first asked for is the south-west one; the player's own comes fifth.)
        let read = |n: usize| jobs.borrow_mut().drain(..n).for_each(|j| j());
        read(8);
        ask(&mut w, at);
        assert!(w.cells.contains_key(&(0, 0)) && !w.ready(at), "the last one is still to come");
        read(1);
        ask(&mut w, at);
        assert!(w.ready(at));
        // Walked east over the edge: the three squares farther on are asked for, none is waited for.
        let mut p = at;
        while p.x < 4200.0 {
            p.x += 300.0;
            ask(&mut w, p);
            assert!(w.ready(p));
        }
        assert_eq!(jobs.borrow().len(), 3);
        // Put elsewhere at once, some of it here already.
        let there = p + Vec3::new(4096.0, 0.0, 0.0);
        ask(&mut w, there);
        assert!(!w.ready(there));
        read(6);
        ask(&mut w, there);
        assert!(w.ready(there));
        // A room is one square.
        w.set_space(Space::Interior(5));
        ask(&mut w, there);
        assert!(!w.ready(there));
        read(1);
        ask(&mut w, there);
        assert!(w.ready(there));
    }

    use super::*;

    #[test]
    fn a_segment_through_a_wall_is_blocked() {
        // A wall in the plane y = 0, from x -100 to 100, z 0 to 200.
        let wall = [[Vec3::new(-100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 200.0)], [Vec3::new(-100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 200.0), Vec3::new(-100.0, 0.0, 200.0)]];
        let through = |a: Vec3, b: Vec3| wall.iter().any(|t| segment_hits(a, b - a, t));
        assert!(through(Vec3::new(0.0, -50.0, 100.0), Vec3::new(0.0, 50.0, 100.0)));
        assert!(!through(Vec3::new(0.0, -50.0, 300.0), Vec3::new(0.0, 50.0, 300.0)), "over it");
        assert!(!through(Vec3::new(0.0, -50.0, 100.0), Vec3::new(0.0, -10.0, 100.0)), "short of it");
        assert!(!through(Vec3::new(200.0, -50.0, 100.0), Vec3::new(200.0, 50.0, 100.0)), "beside it");
    }

    /// What `any_near` finds and its order, against a set of the triangles met (the way it
    /// was found before), and the sight lines against every triangle asked.
    #[test]
    fn the_buckets_find_what_all_the_triangles_say() {
        let mut seed = 7u32;
        let mut r = |k: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) as f32 / 16777216.0 - 0.5) * 2.0 * k
        };
        let triangles: Vec<[[f32; 3]; 3]> = (0..1500)
            .map(|n| {
                let c = [r(1500.0), r(1500.0), r(400.0)];
                let size = if n % 10 == 0 { 700.0 } else { 90.0 };
                [0, 1, 2].map(|_| [c[0] + r(size), c[1] + r(size), c[2] + r(size)])
            })
            .collect();
        let f = CollisionFile { origin: [10.0, -20.0, 5.0], triangles, see_through: 200, materials: Vec::new() };
        let m = Mesh::from_file(&f);
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        let mut found = 0;
        for n in 0..300 {
            let (a, b) = (Vec3::new(r(1800.0), r(1800.0), r(500.0)), Vec3::new(r(1800.0), r(1800.0), r(500.0)));
            let b = if n % 2 == 0 { a + (b - a) * 0.1 } else { b };
            for sight in [false, true] {
                let (lo, hi) = (a.min(b), a.max(b));
                let mut seen = HashSet::new();
                let mut before = Vec::new();
                for x in bucket_of(lo.x)..=bucket_of(hi.x) {
                    for y in bucket_of(lo.y)..=bucket_of(hi.y) {
                        for &i in m.bucket(x, y) {
                            if !(sight && i >= m.solid) && seen.insert(i) {
                                let t = m.tris[i as usize];
                                if t[0].min(t[1]).min(t[2]).cmple(hi).all() && t[0].max(t[1]).max(t[2]).cmpge(lo).all() {
                                    before.push(t);
                                }
                            }
                        }
                    }
                }
                let mut now = Vec::new();
                m.any_near(lo, hi, sight, &mut |t| {
                    now.push(*t);
                    false
                });
                assert_eq!(before, now);
                found += now.len();
                let all = if sight { &m.tris[..m.solid as usize] } else { &m.tris[..] };
                assert_eq!(w.clear_of(a, b, sight), !all.iter().any(|t| segment_hits(a, b - a, t)));
                let d = b - a;
                let side = d.cross(Vec3::Z).normalize_or(Vec3::X);
                let up = side.cross(d).normalize_or(Vec3::Z);
                let mut first = 1.0f32;
                for t in all {
                    for o in [Vec3::ZERO, side * 12.0, -side * 12.0, up * 12.0, -up * 12.0] {
                        first = first.min(segment_at(a, d + o, t).unwrap_or(1.0));
                    }
                }
                assert_eq!(w.fraction_of(a, b, 12.0, &[], sight), first);
            }
        }
        assert!(found > 1000, "{found}");
    }

    #[test]
    fn the_rough_boxes_never_part_what_touches() {
        let rise = (-300.0, 256.0 / 900.0);
        let b = (-1, 2);
        // Bounds on the steps, just off them, outside the bucket and the mesh.
        let at = [-400.0f32, -256.0, -240.0, -239.999, -16.0, -0.001, 0.0, 30.0];
        let up = [-900.0f32, -300.0, -296.485, -10.0, 0.0, 599.9, 600.0, 900.0];
        for (i, &a) in at.iter().enumerate() {
            for (j, &c) in at.iter().enumerate().skip(i) {
                let t = Rough::of(Vec3::new(a, 520.0, up[i]), Vec3::new(c, 530.0, up[j]), b, rise).packed();
                for (k, &d) in at.iter().enumerate() {
                    for (l, &e) in at.iter().enumerate().skip(k) {
                        if d <= c && e >= a && up[k] <= up[j] && up[l] >= up[i] {
                            assert!(Rough::of(Vec3::new(d, 530.0, up[k]), Vec3::new(e, 700.0, up[l]), b, rise).near(t), "{a} {c} {d} {e}");
                        }
                    }
                }
            }
        }
        assert!(!Rough::of(Vec3::new(-250.0, 520.0, 0.0), Vec3::new(-245.0, 521.0, 9.0), b, rise).near(Rough::of(Vec3::new(-100.0, 520.0, 0.0), Vec3::new(-90.0, 521.0, 9.0), b, rise).packed()));
    }

    #[test]
    fn the_nearest_material_is_the_same_as_of_all_the_bucket() {
        let mut seed = 11u32;
        let mut r = |k: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) as f32 / 16777216.0 - 0.5) * 2.0 * k
        };
        let triangles: Vec<[[f32; 3]; 3]> = (0..1500)
            .map(|_| {
                let c = [r(500.0), r(500.0), r(200.0)];
                [0, 1, 2].map(|_| [c[0] + r(60.0), c[1] + r(60.0), c[2] + r(60.0)])
            })
            .collect();
        let materials: Vec<u8> = (0..1500).map(|n| (n % 251) as u8).collect();
        let m = Mesh::from_file(&CollisionFile { origin: [3.0, -7.0, 1.0], triangles, see_through: 100, materials });
        let mut found = 0;
        for _ in 0..600 {
            let p = Vec3::new(r(550.0), r(550.0), r(250.0));
            let mut all: Option<(f32, u8)> = None;
            for &i in m.bucket(bucket_of(p.x), bucket_of(p.y)).iter().filter(|&&i| i < m.solid) {
                let t = m.tris[i as usize];
                let d = closest_on_triangle(p, t[0], t[1], t[2]).distance(p);
                if d <= 8.0 && all.is_none_or(|x| d < x.0) {
                    all = Some((d, m.mats[i as usize]));
                }
            }
            found += all.is_some() as u32;
            assert_eq!(m.nearest_material(p, 8.0), all);
        }
        assert!(found > 50, "{found}");
    }

    #[test]
    fn a_long_sight_line_is_walked_in_pieces() {
        let mut w = floor_world();
        // 900 units across the wall at x = 100: four pieces, the wall in the third.
        assert!(!w.segment_clear(Vec3::new(-450.0, -200.0, 100.0), Vec3::new(450.0, 200.0, 120.0)));
        assert!(!w.segment_clear(Vec3::new(450.0, 200.0, 120.0), Vec3::new(-450.0, -200.0, 100.0)), "either way");
        assert!(w.segment_clear(Vec3::new(-450.0, -200.0, 350.0), Vec3::new(450.0, 200.0, 360.0)), "over it");
        assert!(w.segment_clear(Vec3::new(-450.0, -200.0, 100.0), Vec3::new(90.0, 200.0, 120.0)), "short of it");
    }

    #[test]
    fn camera_edge_detects_an_offset_moving_obstacle() {
        let mut w = floor_world();
        let mut door = Vec::new();
        box_triangles(Vec3::new(55.0, 5.0, 100.0), [Vec3::X, Vec3::Y, Vec3::Z * 45.0], &mut door);
        let a = Vec3::new(0.0, 0.0, 100.0);
        let b = Vec3::new(90.0, 0.0, 100.0);
        assert_eq!(w.clearance_fraction(a, b, 0.0, &door), 1.0);
        assert!(w.clearance_fraction(a, b, 10.0, &door) < 0.65);
    }

    #[test]
    fn closest_point_inside_and_at_corner() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0);
        assert!((closest_on_triangle(Vec3::new(2.0, 2.0, 5.0), a, b, c) - Vec3::new(2.0, 2.0, 0.0)).length() < 1e-5);
        assert!((closest_on_triangle(Vec3::new(-5.0, -5.0, 1.0), a, b, c) - a).length() < 1e-5);
    }

    fn floor_world() -> CollisionWorld {
        let f = CollisionFile {
            origin: [0.0; 3],
            triangles: vec![
                [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
                [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
                // A wall across x = 100.
                [[100.0, -500.0, 0.0], [100.0, 500.0, 0.0], [100.0, 500.0, 300.0]],
                [[100.0, -500.0, 0.0], [100.0, 500.0, 300.0], [100.0, -500.0, 300.0]],
            ],
            see_through: 0,
            materials: vec![0, 0, 9, 9],
        };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        w
    }

    #[test]
    fn inside_a_hollow_wall_is_told_from_beside_it() {
        // A wall 34 thick across y = 0..34 (its two faces), 300 high.
        let mut tris = Vec::new();
        for y in [0.0, 34.0] {
            tris.push([Vec3::new(-500.0, y, 0.0), Vec3::new(500.0, y, 0.0), Vec3::new(500.0, y, 300.0)]);
            tris.push([Vec3::new(-500.0, y, 0.0), Vec3::new(500.0, y, 300.0), Vec3::new(-500.0, y, 300.0)]);
        }
        assert!(walled_in(Vec3::new(0.0, 17.0, 0.0), &tris));
        assert!(!walled_in(Vec3::new(0.0, -20.0, 0.0), &tris));
        assert!(!walled_in(Vec3::new(0.0, 54.0, 0.0), &tris));
    }

    #[test]
    fn a_shot_strikes_the_material_of_the_surface_it_meets() {
        let w = floor_world();
        // On the floor (stone), on the wall (wood), and in the air above both.
        assert_eq!(w.material_at(Vec3::new(-200.0, 0.0, 1.0), 8.0), Some(0));
        assert_eq!(w.material_at(Vec3::new(98.0, 0.0, 150.0), 8.0), Some(9));
        assert_eq!(w.material_at(Vec3::new(-200.0, 0.0, 100.0), 8.0), None);
    }

    #[test]
    fn a_chain_link_fence_stops_the_player_but_not_a_shot() {
        let f = CollisionFile {
            origin: [0.0; 3],
            triangles: vec![
                [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
                [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
                // A see-through fence across x = 100.
                [[100.0, -500.0, 0.0], [100.0, 500.0, 0.0], [100.0, 500.0, 300.0]],
                [[100.0, -500.0, 0.0], [100.0, 500.0, 300.0], [100.0, -500.0, 300.0]],
            ],
            see_through: 2,
            materials: Vec::new(),
        };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        let (a, b) = (Vec3::new(0.0, 0.0, 100.0), Vec3::new(300.0, 0.0, 100.0));
        assert!(!w.segment_clear(a, b));
        assert!(w.sight_clear(a, b));
        assert!(w.segment_first(a, b).is_some());
        assert!(w.sight_first(a, b).is_none());
        assert!(w.sight_fraction(a, b, &[]) >= 1.0);
        // The floor still stops a shot.
        assert!(w.sight_first(a, Vec3::new(0.0, 0.0, -50.0)).is_some());
        let mut c = Character::new(Vec3::new(0.0, 0.0, 1.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..90 {
            c.step(&mut w, &none, Vec2::new(200.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x < 100.0 - RADIUS + 1.0, "walked through the fence: {:?}", c.pos);
    }

    #[test]
    fn a_box_stops_the_player_and_holds_it_up() {
        let mut w = floor_world();
        let none = |_: f32, _: f32| None;
        // A barrel-sized box (half 30, 30, 45) standing on the floor at x = 0, y = 60.
        let mut boxes = Vec::new();
        box_triangles(Vec3::new(0.0, 60.0, 45.0), [Vec3::X * 30.0, Vec3::Y * 30.0, Vec3::Z * 45.0], &mut boxes);
        assert_eq!(boxes.len(), 12);
        let mut c = Character::new(Vec3::new(0.0, -100.0, 1.0));
        for _ in 0..90 {
            c.step_among(&mut w, &boxes, &none, Vec2::new(0.0, 200.0), false, 1.0 / 30.0);
        }
        // Stopped at its near face (y = 30) less the radius, not walked through.
        assert!(c.pos.y < 30.0 - RADIUS + 1.0 && c.pos.y > -30.0, "{:?}", c.pos);
        // Dropped onto its top, it stands there.
        let mut c = Character::new(Vec3::new(0.0, 60.0, 120.0));
        for _ in 0..60 {
            c.step_among(&mut w, &boxes, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!((c.pos.z - 90.0).abs() < 2.0 && c.on_ground, "{:?}", c.pos);
    }

    #[test]
    fn closest_point_of_a_turned_box() {
        let r = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let axes = [r * Vec3::X * 10.0, r * Vec3::Y * 10.0, Vec3::Z * 5.0];
        let q = box_closest(Vec3::new(100.0, 0.0, 0.0), Vec3::ZERO, axes);
        // The corner along +x of a square turned 45 degrees is 10 * sqrt 2 out.
        assert!((q.x - 10.0 * 2f32.sqrt()).abs() < 1e-3 && q.y.abs() < 1e-3, "{q:?}");
        assert_eq!(box_closest(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, axes), Vec3::new(1.0, 1.0, 1.0));
    }

    /// A box from `lo` to `hi` as a room's collision.
    fn room_of(boxes: &[(Vec3, Vec3)]) -> CollisionWorld {
        let mut t = vec![[Vec3::new(-900.0, -900.0, 0.0), Vec3::new(900.0, -900.0, 0.0), Vec3::new(900.0, 900.0, 0.0)], [Vec3::new(-900.0, -900.0, 0.0), Vec3::new(900.0, 900.0, 0.0), Vec3::new(-900.0, 900.0, 0.0)]];
        for (lo, hi) in boxes {
            let h = (*hi - *lo) * 0.5;
            box_triangles((*lo + *hi) * 0.5, [Vec3::X * h.x, Vec3::Y * h.y, Vec3::Z * h.z], &mut t);
        }
        let f = CollisionFile { origin: [0.0; 3], triangles: t.iter().map(|t| t.map(|p| p.to_array())).collect(), see_through: 0, materials: Vec::new() };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        w
    }

    /// Kerbs, boards and boxes up to a step high are walked onto at any pace and slant.
    #[test]
    fn a_low_obstacle_is_stepped_onto_slowly_and_slantwise() {
        for tall in [4.0f32, 12.0, 20.0, 28.0] {
            for pace in [40.0f32, 150.0, RUN_SPEED] {
                for slant in [0.0f32, 30.0, 60.0] {
                    let mut w = room_of(&[(Vec3::new(60.0, -800.0, 0.0), Vec3::new(400.0, 800.0, tall))]);
                    let mut c = Character::new(Vec3::new(0.0, -200.0, 0.0));
                    let want = Vec2::from_angle(slant.to_radians()) * pace;
                    let mut last = c.pos;
                    let frames = (180.0 / want.x * 30.0) as usize;
                    for _ in 0..frames {
                        c.step(&mut w, &|_, _| None, want, false, 1.0 / 30.0);
                        assert!((c.pos - last).truncate().length() < want.length() / 30.0 + STEP_REACH + 1.0, "leapt");
                        last = c.pos;
                    }
                    assert!((c.pos.z - tall).abs() < 1.0 && c.pos.x > 100.0, "{tall} high at {pace}, {slant} aslant: {:?}", c.pos);
                }
            }
        }
    }

    /// A wall with a trim every 25 units is no ladder; one lip on the floor is walked over.
    #[test]
    fn a_walls_trims_are_not_climbed() {
        let mut boxes = vec![(Vec3::new(60.0, -300.0, 0.0), Vec3::new(90.0, 300.0, 600.0))];
        boxes.extend((1..20).map(|k| (Vec3::new(56.0, -300.0, k as f32 * 25.0 - 3.0), Vec3::new(60.0, 300.0, k as f32 * 25.0))));
        let mut w = room_of(&boxes);
        let mut c = Character::new(Vec3::ZERO);
        for k in 0..240 {
            let want = Vec2::from_angle(((k / 30 % 5) as f32 - 2.0) * 0.4) * RUN_SPEED;
            c.step(&mut w, &|_, _| None, want, false, 1.0 / 30.0);
            assert!(c.pos.z < STEP_UP + 1.0, "up the wall: {:?}", c.pos);
        }
        let mut w = room_of(&[(Vec3::new(60.0, -300.0, 0.0), Vec3::new(62.0, 300.0, 10.0))]);
        let mut c = Character::new(Vec3::ZERO);
        for _ in 0..60 {
            c.step(&mut w, &|_, _| None, Vec2::new(150.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x > 120.0 && c.pos.z < 1.0, "over the lip: {:?}", c.pos);
    }

    /// A crowd pressing the player against a wall leaves them before it, on the floor.
    #[test]
    fn a_crowd_does_not_press_the_player_into_a_wall_or_up_it() {
        let mut w = room_of(&[(Vec3::new(60.0, -300.0, 0.0), Vec3::new(75.0, 300.0, 300.0)), (Vec3::new(52.0, -300.0, 40.0), Vec3::new(60.0, 300.0, 46.0))]);
        let mut c = Character::new(Vec3::ZERO);
        for k in 0..200 {
            c.step(&mut w, &|_, _| None, Vec2::ZERO, false, 1.0 / 30.0);
            c.shove(&mut w, &[], Vec2::new(12.0, if k % 40 < 20 { 6.0 } else { -6.0 }));
            assert!(c.pos.z.abs() < 1.0 && c.pos.x < 60.0 - RADIUS + 1.5, "{k}: {:?}", c.pos);
        }
        c.shove(&mut w, &[], Vec2::new(-30.0, 0.0));
        assert!(c.pos.x < 20.0, "away from it again: {:?}", c.pos);
    }

    #[test]
    fn climbs_stairs_of_15_units() {
        let mut tris = vec![
            [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
            [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
        ];
        // Five steps, 15 high and 30 deep, from x = 50.
        for k in 0..5 {
            let (x0, x1, z) = (50.0 + 30.0 * k as f32, 500.0, 15.0 * (k + 1) as f32);
            tris.push([[x0, -200.0, z], [x1, -200.0, z], [x1, 200.0, z]]);
            tris.push([[x0, -200.0, z], [x1, 200.0, z], [x0, 200.0, z]]);
            tris.push([[x0, -200.0, z - 15.0], [x0, 200.0, z - 15.0], [x0, 200.0, z]]);
            tris.push([[x0, -200.0, z - 15.0], [x0, 200.0, z], [x0, -200.0, z]]);
        }
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&CollisionFile { origin: [0.0; 3], triangles: tris, see_through: 0, materials: Vec::new() }))));
        let mut c = Character::new(Vec3::new(0.0, 0.0, 1.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..90 {
            c.step(&mut w, &none, Vec2::new(150.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x > 250.0 && (c.pos.z - 75.0).abs() < 2.0, "{:?}", c.pos);
    }

    #[test]
    fn small_drop_onto_an_interior_floor_stays_grounded() {
        let mut w = floor_world();
        let mut platform = Vec::new();
        box_triangles(Vec3::new(-200.0, 0.0, 9.0), [Vec3::X * 35.0, Vec3::Y * 80.0, Vec3::Z * 9.0], &mut platform);
        let mut c = Character::new(Vec3::new(-200.0, 0.0, 18.0));
        let none = |_: f32, _: f32| None;
        c.step_among(&mut w, &platform, &none, Vec2::ZERO, false, 1.0 / 30.0);
        assert!(c.on_ground);
        for _ in 0..12 {
            c.step_among(&mut w, &platform, &none, Vec2::new(240.0, 0.0), false, 1.0 / 30.0);
            assert!(c.on_ground, "lost footing at {:?}", c.pos);
        }
        assert!((c.pos.z).abs() < 0.5);
        assert!(c.draw_offset().z > 0.0, "the lowered feet and the camera should be at different heights");
    }

    #[test]
    fn diving_and_ascending_use_the_same_water_surface() {
        let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
        w.cells.insert((0, 0), None);
        let terrain = |_, _| Some(-300.0);
        let water = |_, _| Some(120.0);
        let mut c = Character::new(Vec3::new(100.0, 100.0, 70.0));
        for _ in 0..30 {
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, SwimInput::default(), 1.0 / 30.0);
        }
        assert!(c.swimming);
        let start = c.pos.z;
        for _ in 0..30 {
            let dive = SwimInput { velocity: -Vec3::Z * 100.0, ascend: false };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, dive, 1.0 / 30.0);
        }
        assert!(c.pos.z < start - 90.0 && c.eye().z < 120.0);
        for _ in 0..60 {
            let ascend = SwimInput { velocity: Vec3::ZERO, ascend: true };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, ascend, 1.0 / 30.0);
        }
        assert!(c.swimming && c.eye().z > 120.0);
        assert!((c.pos.z - (120.0 - FLOAT_DEPTH)).abs() < 0.1);
    }

    #[test]
    fn a_swimmer_leaps_out_only_above_its_floating_height() {
        let terrain = |_: f32, _: f32| Some(-400.0);
        let water = |_: f32, _: f32| Some(120.0);
        let highest = |start: f32| {
            let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
            w.cells.insert((0, 0), None);
            let mut c = Character::new(Vec3::new(100.0, 100.0, start));
            c.swimming = true;
            (0..60).fold(f32::MIN, |top, i| {
                c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, i == 0, SwimInput::default(), 1.0 / 30.0);
                top.max(c.pos.z)
            })
        };
        let float = 120.0 - FLOAT_DEPTH;
        assert!((highest(float) - float).abs() < 1.0);
        let up = highest(float + 40.0) - (float + 40.0);
        assert!((110.0..135.0).contains(&up), "{up}");
    }

    #[test]
    fn a_swimmer_can_walk_out_via_a_shallow_bank() {
        let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
        w.cells.insert((0, 0), None);
        let terrain = |x: f32, _| Some((x - 215.0) * 0.4);
        let water = |x: f32, _| (x < 275.0).then_some(120.0);
        let mut c = Character::new(Vec3::new(100.0, 100.0, 120.0 - FLOAT_DEPTH));
        for _ in 0..51 {
            let forward = SwimInput { velocity: Vec3::X * 140.0, ascend: false };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::X * 140.0, false, forward, 1.0 / 30.0);
        }
        assert!(c.pos.x > 300.0 && c.on_ground && !c.swimming, "{:?}", c.pos);
    }

    fn space_of(triangles: Vec<[[f32; 3]; 3]>) -> CollisionWorld {
        let n = triangles.len();
        let f = CollisionFile { origin: [0.0; 3], triangles, see_through: 0, materials: vec![0; n] };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        w
    }

    fn quad(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> [[[f32; 3]; 3]; 2] {
        [[a, b, c], [a, c, d]]
    }

    fn fall(w: &mut CollisionWorld, from: Vec3, want: Vec2, frames: u32) -> Character {
        let mut c = Character::new(from);
        for _ in 0..frames {
            c.step(w, &|_, _| None, want, false, 1.0 / 30.0);
        }
        c
    }

    /// A wall with a trim 6 units deep 60 up, and a sheer panel's bare top edge 80 up: neither
    /// holds a player who comes down on it. A shelf 30 deep and a step do.
    #[test]
    fn a_walls_trim_is_no_place_to_stand() {
        let floor = quad([-300.0, -300.0, 0.0], [300.0, -300.0, 0.0], [300.0, 300.0, 0.0], [-300.0, 300.0, 0.0]);
        let ledge = |deep: f32| {
            let mut t = floor.to_vec();
            t.extend(quad([100.0, -300.0, 0.0], [100.0, 300.0, 0.0], [100.0, 300.0, 300.0], [100.0, -300.0, 300.0]));
            t.extend(quad([100.0 - deep, -300.0, 60.0], [100.0, -300.0, 60.0], [100.0, 300.0, 60.0], [100.0 - deep, 300.0, 60.0]));
            t.extend(quad([100.0 - deep, -300.0, 50.0], [100.0 - deep, 300.0, 50.0], [100.0 - deep, 300.0, 60.0], [100.0 - deep, -300.0, 60.0]));
            space_of(t)
        };
        for want in [Vec2::ZERO, Vec2::new(200.0, 0.0)] {
            let c = fall(&mut ledge(6.0), Vec3::new(79.5, 0.0, 110.0), want, 60);
            assert!(c.on_ground && c.pos.z < 1.0, "trim, {want}: {:?}", c.pos);
            let c = fall(&mut ledge(30.0), Vec3::new(79.0, 0.0, 110.0), want, 60);
            assert!(c.on_ground && (c.pos.z - 60.0).abs() < 1.0, "shelf, {want}: {:?}", c.pos);
        }
        let mut t = floor.to_vec();
        t.extend(quad([0.0, -300.0, 0.0], [0.0, 300.0, 0.0], [0.0, 300.0, 80.0], [0.0, -300.0, 80.0]));
        for x in [0.0, 4.0, -9.0] {
            let c = fall(&mut space_of(t.clone()), Vec3::new(x, 0.0, 130.0), Vec2::ZERO, 90);
            assert!(c.on_ground && c.pos.z < 1.0 && c.pos.x.abs() > 19.0, "edge from {x}: {:?}", c.pos);
        }
    }

    /// Wedged between two edges with nowhere to slip, the player stands after a moment and
    /// can jump out.
    #[test]
    fn a_wedged_player_can_jump_again() {
        let mut t = Vec::new();
        for x in [-14.0f32, 14.0] {
            t.extend(quad([x, -300.0, 0.0], [x, 300.0, 0.0], [x, 300.0, 80.0], [x, -300.0, 80.0]));
        }
        let mut w = space_of(t);
        let mut c = fall(&mut w, Vec3::new(0.0, 0.0, 130.0), Vec2::ZERO, 60);
        assert!(c.pos.z > 40.0, "{:?}", c.pos);
        let z = c.pos.z;
        let mut top = z;
        for k in 0..30 {
            c.step(&mut w, &|_, _| None, Vec2::ZERO, k < 15, 1.0 / 30.0);
            top = top.max(c.pos.z);
        }
        assert!(top > z + 15.0, "{z} to {top}");
    }

    #[test]
    fn falls_onto_floor_and_stops_at_wall() {
        let mut w = floor_world();
        let mut c = Character::new(Vec3::new(0.0, 0.0, 50.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z.abs() < 1.0, "{:?}", c.pos);
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::new(RUN_SPEED, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x <= 100.0 - RADIUS + 0.5 && c.pos.x > 70.0, "{:?}", c.pos);
        // Jumps and lands.
        c.step(&mut w, &none, Vec2::ZERO, true, 1.0 / 30.0);
        assert!(c.pos.z > 5.0 && !c.on_ground);
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z.abs() < 1.0);
    }

    /// A ramp of `deg` degrees rising along +x from x = 0.
    fn ramp(deg: f32) -> CollisionWorld {
        let rise = 600.0 * deg.to_radians().tan();
        space_of(quad([0.0, -300.0, 0.0], [600.0, -300.0, rise], [600.0, 300.0, rise], [0.0, 300.0, 0.0]).to_vec())
    }

    #[test]
    fn standing_on_a_slope_that_can_be_walked_moves_nowhere() {
        for deg in [30.0f32, 40.0, 45.0] {
            for fps in [20.0f32, 30.0, 60.0] {
                let mut w = ramp(deg);
                let mut c = Character::new(Vec3::new(300.0, 0.0, 300.0 * deg.to_radians().tan() + 12.0));
                for _ in 0..fps as usize {
                    c.step(&mut w, &|_, _| None, Vec2::ZERO, false, 1.0 / fps);
                }
                let rest = c.pos;
                for _ in 0..(10.0 * fps) as usize {
                    c.step(&mut w, &|_, _| None, Vec2::ZERO, false, 1.0 / fps);
                    assert!(c.on_ground, "{deg} deg at {fps} fps: lost the ground at {:?}", c.pos);
                }
                assert!((c.pos - rest).length() < 0.05, "{deg} deg at {fps} fps: crept {rest:?} to {:?}", c.pos);
            }
        }
    }

    /// A boulder as a ridge of faces: up 45 and 30 degrees, flat, down 30 and 45.
    fn boulder() -> CollisionWorld {
        let mut t = quad([-300.0, -300.0, 0.0], [700.0, -300.0, 0.0], [700.0, 300.0, 0.0], [-300.0, 300.0, 0.0]).to_vec();
        let p = [[100.0f32, 0.0], [140.0, 40.0], [192.0, 70.0], [252.0, 70.0], [304.0, 40.0], [344.0, 0.0]];
        for s in p.windows(2) {
            t.extend(quad([s[0][0], -300.0, s[0][1]], [s[1][0], -300.0, s[1][1]], [s[1][0], 300.0, s[1][1]], [s[0][0], 300.0, s[0][1]]));
        }
        space_of(t)
    }

    #[test]
    fn walking_over_a_boulder_follows_it() {
        let steepest = 47.0f32.to_radians().tan();
        for pace in [60.0f32, 150.0, RUN_SPEED] {
            for fps in [20.0f32, 30.0, 60.0] {
                let mut w = boulder();
                let mut c = Character::new(Vec3::new(0.0, 0.0, 0.5));
                for _ in 0..10 {
                    c.step(&mut w, &|_, _| None, Vec2::ZERO, false, 1.0 / fps);
                }
                let way = pace / fps;
                let mut last = c.pos;
                for _ in 0..(450.0 / way) as usize {
                    c.step(&mut w, &|_, _| None, Vec2::new(pace, 0.0), false, 1.0 / fps);
                    let d = c.pos - last;
                    let what = format!("{pace} at {fps} fps, {last:?} to {:?}", c.pos);
                    assert!(c.on_ground, "left the ground: {what}");
                    assert!(c.vel.z < 0.5, "thrown up at {}: {what}", c.vel.z);
                    assert!(d.truncate().length() < way + 0.5, "faster than asked: {what}");
                    assert!(d.z.abs() < way * steepest + 1.0, "more than the slope asks: {what}");
                    last = c.pos;
                }
                assert!(c.pos.x > 380.0 && c.pos.z < 1.0, "{pace} at {fps} fps: {:?}", c.pos);
            }
        }
    }

    /// A face of 55 degrees from the floor at x = 100: too steep, and no ramp into the air.
    fn cliff() -> CollisionWorld {
        let mut t = quad([-300.0, -300.0, 0.0], [300.0, -300.0, 0.0], [300.0, 300.0, 0.0], [-300.0, 300.0, 0.0]).to_vec();
        t.extend(quad([100.0, -300.0, 0.0], [240.0, -300.0, 200.0], [240.0, 300.0, 200.0], [100.0, 300.0, 0.0]));
        space_of(t)
    }

    #[test]
    fn running_at_a_too_steep_face_gives_no_lift() {
        let mut w = cliff();
        let mut c = Character::new(Vec3::new(0.0, 0.0, 0.5));
        for k in 0..70 {
            c.step(&mut w, &|_, _| None, if k < 10 { Vec2::ZERO } else { Vec2::new(RUN_SPEED, 0.0) }, false, 1.0 / 30.0);
            assert!(c.vel.z < 1.0 && c.pos.z < 2.0, "{k}: lifted, {:?} at {:?}", c.vel, c.pos);
        }
    }

    #[test]
    fn a_too_steep_face_is_still_slid_off() {
        let mut w = cliff();
        let mut c = Character::new(Vec3::new(170.0, 0.0, 130.0));
        for _ in 0..120 {
            c.step(&mut w, &|_, _| None, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z < 1.0 && c.pos.x < 95.0, "{:?}", c.pos);
    }
}
