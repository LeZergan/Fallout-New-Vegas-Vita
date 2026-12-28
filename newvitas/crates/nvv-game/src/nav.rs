//! Navigation over the cooked navmeshes (`nvv_cooked::nav`, made by `nvv-navcook` from
//! NVForever's nav graph): the cells around a point (3×3 outside, the whole interior
//! inside) read on workers, the triangle under a point, A* over triangles and the funnel
//! ("simple stupid funnel") to straighten the corridor into waypoints, and the navmesh's
//! height under a point (creatures walk on it, floors of interiors included).
//!
//! NVForever's own `fnv_nav` keeps the whole load order's graph; this keeps a few cells, as
//! the Vita's memory wants.

use glam::{Vec2, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::nav::{exterior_path, interior_path, NavFile, COVER_EDGE, NONE};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

const CELL: f32 = 4096.0;
const BUCKET: f32 = 512.0;
/// Most triangles A* opens before giving up.
const MAX_OPEN: usize = 4000;
/// A point is on a triangle whose plane is within this below or above it.
const BELOW: f32 = 160.0;
const ABOVE: f32 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Ext(u32, i32, i32),
    Int(u32),
}

struct Tri {
    id: u32,
    p: [Vec3; 3],
    next: [u32; 3],
    /// `next` as indices in this cell; [`NONE`] where there is none or it lies in another cell.
    here: [u32; 3],
    centre: Vec3,
    /// Which edges have cover beyond them.
    cover: [bool; 3],
}

/// A cell's triangles and a bucket grid over them for point lookups.
pub struct NavCell {
    tris: Vec<Tri>,
    origin: Vec2,
    cols: usize,
    rows: usize,
    buckets: Vec<Vec<u32>>,
    /// Which triangles of the cell are joined within it: a number each, below `parts`.
    part: Vec<u32>,
    parts: u32,
    /// The cell's edges into other cells: a triangle's index here and the other's id.
    outward: Vec<(u32, u32)>,
}

/// The one `a` stands under in a forest of numbers.
fn root(up: &mut [u32], mut a: u32) -> u32 {
    while up[a as usize] != a {
        up[a as usize] = up[up[a as usize] as usize];
        a = up[a as usize];
    }
    a
}

/// Joins the two in a forest of numbers.
fn join(up: &mut [u32], a: u32, b: u32) {
    let (a, b) = (root(up, a), root(up, b));
    up[a.max(b) as usize] = a.min(b);
}

impl NavCell {
    fn build(f: &NavFile) -> NavCell {
        let mut tris: Vec<Tri> = f
            .tris
            .iter()
            .map(|t| {
                let p = t.v.map(|v| Vec3::from(f.vertices[v as usize]));
                Tri { id: t.id, p, next: t.next, here: [NONE; 3], centre: (p[0] + p[1] + p[2]) / 3.0, cover: COVER_EDGE.map(|b| t.flags & b != 0) }
            })
            .collect();
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for t in &tris {
            for p in &t.p {
                lo = lo.min(p.truncate());
                hi = hi.max(p.truncate());
            }
        }
        if tris.is_empty() {
            lo = Vec2::ZERO;
            hi = Vec2::ZERO;
        }
        let cols = (((hi.x - lo.x) / BUCKET).ceil() as usize).clamp(1, 256);
        let rows = (((hi.y - lo.y) / BUCKET).ceil() as usize).clamp(1, 256);
        let mut buckets = vec![Vec::new(); cols * rows];
        for (i, t) in tris.iter().enumerate() {
            let (a, b) = (t.p.iter().fold(Vec2::splat(f32::MAX), |m, p| m.min(p.truncate())), t.p.iter().fold(Vec2::splat(f32::MIN), |m, p| m.max(p.truncate())));
            let c0 = (((a.x - lo.x) / BUCKET) as usize).min(cols - 1);
            let c1 = (((b.x - lo.x) / BUCKET) as usize).min(cols - 1);
            let r0 = (((a.y - lo.y) / BUCKET) as usize).min(rows - 1);
            let r1 = (((b.y - lo.y) / BUCKET) as usize).min(rows - 1);
            for r in r0..=r1 {
                for c in c0..=c1 {
                    buckets[r * cols + c].push(i as u32);
                }
            }
        }
        // Who joins whom, worked out here on the worker: a search asks it of every triangle.
        let by_id: HashMap<u32, u32> = tris.iter().enumerate().map(|(i, t)| (t.id, i as u32)).collect();
        let mut up: Vec<u32> = (0..tris.len() as u32).collect();
        let mut outward = Vec::new();
        for i in 0..tris.len() {
            for k in 0..3 {
                let n = tris[i].next[k];
                match by_id.get(&n) {
                    _ if n == NONE => {}
                    Some(&j) => {
                        tris[i].here[k] = j;
                        join(&mut up, i as u32, j);
                    }
                    None => outward.push((i as u32, n)),
                }
            }
        }
        let mut numbers: HashMap<u32, u32> = HashMap::new();
        let part = (0..tris.len() as u32)
            .map(|i| {
                let (r, n) = (root(&mut up, i), numbers.len() as u32);
                *numbers.entry(r).or_insert(n)
            })
            .collect();
        NavCell { tris, origin: lo, cols, rows, buckets, part, parts: numbers.len() as u32, outward }
    }

    fn bucket(&self, p: Vec2) -> Option<&[u32]> {
        let d = p - self.origin;
        if d.x < 0.0 || d.y < 0.0 {
            return None;
        }
        let (c, r) = ((d.x / BUCKET) as usize, (d.y / BUCKET) as usize);
        (c < self.cols && r < self.rows).then(|| self.buckets[r * self.cols + c].as_slice())
    }
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// Height of the triangle's plane at `p` (x, y).
fn plane_z(t: &[Vec3; 3], p: Vec2) -> f32 {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    if n.z.abs() < 1e-6 {
        return t[0].z.max(t[1].z).max(t[2].z);
    }
    t[0].z - (n.x * (p.x - t[0].x) + n.y * (p.y - t[0].y)) / n.z
}

fn inside(t: &[Vec3; 3], p: Vec2) -> bool {
    let (a, b, c) = (t[0].truncate(), t[1].truncate(), t[2].truncate());
    let (d1, d2, d3) = (cross(b - a, p - a), cross(c - b, p - b), cross(a - c, p - c));
    let neg = d1 < -1e-3 || d2 < -1e-3 || d3 < -1e-3;
    let pos = d1 > 1e-3 || d2 > 1e-3 || d3 > 1e-3;
    !(neg && pos)
}

type Loaded = (Key, Option<NavCell>);

pub struct NavWorld {
    dir: PathBuf,
    cells: HashMap<Key, NavCell>,
    /// Triangle id → (cell, index in it).
    index: HashMap<u32, (Key, u32)>,
    /// Each cell's parts as numbers over all the cells: two triangles of different ones have
    /// no way between them.
    islands: HashMap<Key, Vec<u32>>,
    pending: HashSet<Key>,
    missing: HashSet<Key>,
    again: nvv_cooked::again::Again<Key>,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    /// Read on the calling thread (tests, the PC examples).
    pub sync: bool,
}

/// What A* found: waypoints from the start to the goal (the start left out).
pub type Waypoints = Vec<Vec3>;

/// A triangle to look at (its cell's place in the search's row and its index there), the one
/// with the least way first.
#[derive(PartialEq)]
struct Open(f32, (u32, u32));
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.0.total_cmp(&self.0)
    }
}

/// How far off the mesh the start and the goal of a way may lie.
const START_OFF: f32 = 128.0;
const GOAL_OFF: f32 = 300.0;

impl NavWorld {
    pub fn new(dir: &Path) -> NavWorld {
        let (tx, rx) = channel();
        NavWorld { dir: dir.to_path_buf(), cells: HashMap::new(), index: HashMap::new(), islands: HashMap::new(), pending: HashSet::new(), missing: HashSet::new(), again: Default::default(), tx, rx, sync: false }
    }

    /// Whether any navmesh was cooked.
    pub fn available(dir: &Path) -> bool {
        nvv_cooked::worldpak::has(dir, nvv_cooked::nav::NAV_DIR)
    }

    pub fn triangle_count(&self) -> usize {
        self.cells.values().map(|c| c.tris.len()).sum()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    fn file(dir: &Path, key: Key) -> PathBuf {
        dir.join(match key {
            Key::Ext(w, x, y) => exterior_path(w, x, y),
            Key::Int(c) => interior_path(c),
        })
    }

    fn read(dir: &Path, key: Key) -> Option<NavCell> {
        let bytes = nvv_cooked::worldpak::read(dir, &Self::file(dir, key))?;
        NavFile::from_bytes(&bytes).ok().map(|f| NavCell::build(&f))
    }

    fn insert(&mut self, key: Key, cell: Option<NavCell>) {
        self.pending.remove(&key);
        match cell {
            Some(c) => {
                self.again.done(&key);
                for (i, t) in c.tris.iter().enumerate() {
                    self.index.insert(t.id, (key, i as u32));
                }
                self.cells.insert(key, c);
            }
            None if nvv_cooked::worldpak::holds(&self.dir, &Self::file(&self.dir, key)) && self.again.failed(key, Instant::now()) => {}
            None => {
                self.missing.insert(key);
            }
        }
    }

    /// Numbers the parts of the cells anew, joined over the cells' borders.
    fn join_cells(&mut self) {
        let mut first: HashMap<Key, u32> = HashMap::new();
        let mut n = 0;
        for (k, c) in &self.cells {
            first.insert(*k, n);
            n += c.parts;
        }
        let mut up: Vec<u32> = (0..n).collect();
        for (k, c) in &self.cells {
            for &(i, to) in &c.outward {
                let Some(&(l, j)) = self.index.get(&to) else { continue };
                let Some(other) = self.cells.get(&l) else { continue };
                join(&mut up, first[k] + c.part[i as usize], first[&l] + other.part[j as usize]);
            }
        }
        self.islands = self.cells.iter().map(|(k, c)| (*k, (0..c.parts).map(|p| root(&mut up, first[k] + p)).collect())).collect();
    }

    /// The number of the part of the mesh a triangle belongs to.
    fn island(&self, id: u32) -> Option<u32> {
        let (k, i) = self.index.get(&id)?;
        self.islands.get(k)?.get(*self.cells.get(k)?.part.get(*i as usize)? as usize).copied()
    }

    /// Keeps the cells around `pos` in `place` (3×3 outside, the interior inside) and frees
    /// the others; new ones are read with `spawn` (or here when `sync`).
    pub fn update(&mut self, place: Place, pos: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        let mut changed = false;
        while let Ok((k, c)) = self.rx.try_recv() {
            self.insert(k, c);
            changed = true;
        }
        let want: Vec<Key> = match place {
            Place::Interior(c) => vec![Key::Int(c)],
            Place::Exterior(w) => {
                let (gx, gy) = ((pos.x / CELL).floor() as i32, (pos.y / CELL).floor() as i32);
                (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| Key::Ext(w, gx + dx, gy + dy))).collect()
            }
        };
        let gone: Vec<Key> = self.cells.keys().copied().filter(|k| !want.contains(k)).collect();
        for k in gone {
            if let Some(c) = self.cells.remove(&k) {
                changed = true;
                for t in &c.tris {
                    self.index.remove(&t.id);
                }
            }
        }
        self.missing.retain(|k| want.contains(k));
        self.again.retain(|k| want.contains(k));
        let now = Instant::now();
        for k in want {
            if self.cells.contains_key(&k) || self.pending.contains(&k) || self.missing.contains(&k) || self.again.waits(&k, now) {
                continue;
            }
            if self.sync {
                let c = Self::read(&self.dir, k);
                self.insert(k, c);
                changed = true;
            } else {
                self.pending.insert(k);
                let (dir, tx) = (self.dir.clone(), self.tx.clone());
                spawn(Box::new(move || {
                    let _ = tx.send((k, nvv_cooked::again::tried(|| Self::read(&dir, k)).flatten()));
                }));
            }
        }
        if changed {
            self.join_cells();
        }
    }

    fn tri(&self, id: u32) -> Option<&Tri> {
        let (k, i) = self.index.get(&id)?;
        self.cells.get(k).map(|c| &c.tris[*i as usize])
    }

    /// The triangle under `pos` (its plane within a step below or above), the nearest in
    /// height when several are.
    pub fn tri_at(&self, pos: Vec3) -> Option<u32> {
        let p = pos.truncate();
        let mut best: Option<(u32, f32)> = None;
        for c in self.cells.values() {
            let Some(list) = c.bucket(p) else { continue };
            for &i in list {
                let t = &c.tris[i as usize];
                if !inside(&t.p, p) {
                    continue;
                }
                let dz = plane_z(&t.p, p) - pos.z;
                if dz > ABOVE || dz < -BELOW {
                    continue;
                }
                if best.is_none_or(|(_, b)| dz.abs() < b) {
                    best = Some((t.id, dz.abs()));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The triangle nearest `pos` within `radius` (by its centre), for a goal off the mesh.
    pub fn nearest(&self, pos: Vec3, radius: f32) -> Option<u32> {
        let mut best: Option<(u32, f32)> = None;
        for c in self.cells.values() {
            for t in &c.tris {
                let d = t.centre.distance(pos);
                if d < radius && best.is_none_or(|(_, b)| d < b) {
                    best = Some((t.id, d));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The navmesh's height under `pos`, if a triangle is there.
    pub fn height_at(&self, pos: Vec3) -> Option<f32> {
        let t = self.tri(self.tri_at(pos)?)?;
        Some(plane_z(&t.p, pos.truncate()))
    }

    /// The walkable point nearest `at` (seen from above), within `within` of it and about its
    /// height.
    pub fn footing(&self, at: Vec3, within: f32) -> Option<Vec3> {
        if let Some(z) = self.height_at(at) {
            return Some(at.truncate().extend(z));
        }
        self.edge_point(at, within).map(|(_, q)| q)
    }

    /// The point nearest `at`, off the mesh, on the edge of a triangle, and that triangle.
    fn edge_point(&self, at: Vec3, within: f32) -> Option<(u32, Vec3)> {
        let p = at.truncate();
        let mut best: Option<(f32, u32, Vec3)> = None;
        for c in self.cells.values() {
            for t in &c.tris {
                if t.p.iter().all(|v| v.x < p.x - within) || t.p.iter().all(|v| v.x > p.x + within) || t.p.iter().all(|v| v.y < p.y - within) || t.p.iter().all(|v| v.y > p.y + within) {
                    continue;
                }
                for k in 0..3 {
                    let (a, b) = (t.p[k], t.p[(k + 1) % 3]);
                    let along = (b - a).truncate();
                    let share = ((p - a.truncate()).dot(along) / along.length_squared().max(1e-6)).clamp(0.0, 1.0);
                    let q = a.lerp(b, share);
                    let d = q.truncate().distance(p);
                    if d <= within && (-BELOW..=ABOVE).contains(&(q.z - at.z)) && best.is_none_or(|(b, ..)| d < b) {
                        best = Some((d, t.id, q));
                    }
                }
            }
        }
        best.map(|(_, id, q)| (id, q))
    }

    /// The navmesh's edges with cover beyond them whose middles lie within `radius` of `at`
    /// (NVForever `NavGraph::cover_edges_near`).
    pub fn cover_edges(&self, at: Vec3, radius: f32) -> Vec<crate::tactics::Side> {
        let mut out = Vec::new();
        for t in self.cells.values().flat_map(|c| &c.tris) {
            for k in (0..3).filter(|k| t.cover[*k]) {
                let (a, b) = (t.p[k], t.p[(k + 1) % 3]);
                let middle = (a + b) * 0.5;
                let along = (b - a).truncate();
                if middle.truncate().distance(at.truncate()) > radius || along.length() < 1.0 {
                    continue;
                }
                let n = Vec2::new(along.y, -along.x).normalize();
                let inward = (t.centre - middle).truncate().dot(n) > 0.0;
                out.push(crate::tactics::Side { a, b, out: if inward { -n } else { n } });
            }
        }
        out
    }

    /// A path from `from` to `to` over the loaded navmesh: waypoints (the start left out,
    /// the goal last). An end off the mesh is taken at the walkable point nearest it (the
    /// start within [`START_OFF`], the goal within [`GOAL_OFF`]; NVForever `fnv_nav::path`
    /// takes both so). None when there is none or no way joins them. Before, one who had cut
    /// a corner a few units off the mesh found no way anywhere again and stood there.
    pub fn path(&self, from: Vec3, to: Vec3) -> Option<Waypoints> {
        let on = |p: Vec3, off: f32| self.tri_at(p).map(|t| (t, p)).or_else(|| self.edge_point(p, off));
        let (start, first) = on(from, START_OFF)?;
        let (goal, last) = match on(to, GOAL_OFF) {
            Some(g) => g,
            None => {
                let t = self.nearest(to, GOAL_OFF)?;
                (t, self.tri(t)?.centre)
            }
        };
        let corridor = self.astar(start, goal, last)?;
        let mut way = self.funnel(&corridor, first, last);
        if first != from {
            way.insert(0, first);
        }
        Some(way)
    }

    /// A* over triangles (cost and estimate: distances between centres). One with no way to
    /// its goal asked twice a second: 17 ms each time on the Vita, all it could reach opened
    /// through hash maps (2026-12-24); parts of the mesh nothing joins are known before, and
    /// the search goes by the cells' own indices.
    fn astar(&self, start: u32, goal: u32, to: Vec3) -> Option<Vec<u32>> {
        if let (Some(a), Some(b)) = (self.island(start), self.island(goal)) {
            if a != b {
                return None;
            }
        }
        // The triangles of all the cells in one row, each cell's from `base` on.
        let mut cells: Vec<(Key, &NavCell, u32)> = Vec::with_capacity(self.cells.len());
        let mut n = 0u32;
        for (k, c) in &self.cells {
            cells.push((*k, c, n));
            n += c.tris.len() as u32;
        }
        let at = |id: u32| {
            let (k, i) = self.index.get(&id)?;
            cells.iter().position(|c| c.0 == *k).map(|c| (c as u32, *i))
        };
        let (Some(first), Some(last)) = (at(start), at(goal)) else { return None };
        let row = |(c, i): (u32, u32)| (cells[c as usize].2 + i) as usize;
        let mut came: Vec<(u32, u32)> = vec![(NONE, NONE); n as usize];
        let mut cost: Vec<f32> = vec![f32::INFINITY; n as usize];
        let mut open = BinaryHeap::new();
        cost[row(first)] = 0.0;
        open.push(Open(0.0, first));
        let mut opened = 0;
        while let Some(Open(_, cur)) = open.pop() {
            if cur == last {
                let id = |(c, i): (u32, u32)| cells[c as usize].1.tris[i as usize].id;
                let mut out = vec![goal];
                let mut c = came[row(cur)];
                while c.0 != NONE {
                    out.push(id(c));
                    c = came[row(c)];
                }
                out.reverse();
                return Some(out);
            }
            opened += 1;
            if opened > MAX_OPEN {
                return None;
            }
            let t = &cells[cur.0 as usize].1.tris[cur.1 as usize];
            let g = cost[row(cur)];
            for k in 0..3 {
                let next = match t.here[k] {
                    _ if t.next[k] == NONE => continue,
                    NONE => match at(t.next[k]) {
                        Some(next) => next,
                        None => continue,
                    },
                    i => (cur.0, i),
                };
                let centre = cells[next.0 as usize].1.tris[next.1 as usize].centre;
                let ng = g + t.centre.distance(centre);
                let r = row(next);
                if ng < cost[r] {
                    cost[r] = ng;
                    came[r] = cur;
                    open.push(Open(ng + centre.distance(to), next));
                }
            }
        }
        None
    }

    /// The shared edge of `a` and `b` as (left, right) for one walking from `a` into `b`.
    fn portal(&self, a: u32, b: u32) -> Option<(Vec3, Vec3)> {
        let ta = self.tri(a)?;
        let k = ta.next.iter().position(|&n| n == b)?;
        let (u, v) = (ta.p[k], ta.p[(k + 1) % 3]);
        let tb = self.tri(b)?;
        let d = (tb.centre - ta.centre).truncate();
        // Left of the way: positive cross product (x east, y north).
        Some(if cross(d, (u - ta.centre).truncate()) >= cross(d, (v - ta.centre).truncate()) { (u, v) } else { (v, u) })
    }

    /// Straightens a corridor of triangles into waypoints (the simple stupid funnel).
    fn funnel(&self, corridor: &[u32], from: Vec3, to: Vec3) -> Waypoints {
        let mut portals: Vec<(Vec3, Vec3)> = vec![(from, from)];
        for w in corridor.windows(2) {
            if let Some(p) = self.portal(w[0], w[1]) {
                portals.push(p);
            }
        }
        portals.push((to, to));
        // area > 0: c is left of a→b.
        let area = |a: Vec3, b: Vec3, c: Vec3| cross((b - a).truncate(), (c - a).truncate());
        let mut out = Vec::new();
        let (mut apex, mut left, mut right) = (from, from, from);
        let (mut left_i, mut right_i) = (0usize, 0usize);
        let mut i = 1;
        while i < portals.len() {
            let (l, r) = portals[i];
            // Tighten the right side.
            if area(apex, right, r) >= 0.0 {
                if apex.truncate() == right.truncate() || area(apex, left, r) < 0.0 {
                    right = r;
                    right_i = i;
                } else {
                    // The right crossed the left: the left is a corner.
                    out.push(left);
                    apex = left;
                    right = apex;
                    right_i = left_i;
                    i = left_i + 1;
                    continue;
                }
            }
            // Tighten the left side.
            if area(apex, left, l) <= 0.0 {
                if apex.truncate() == left.truncate() || area(apex, right, l) > 0.0 {
                    left = l;
                    left_i = i;
                } else {
                    out.push(right);
                    apex = right;
                    left = apex;
                    left_i = right_i;
                    i = right_i + 1;
                    continue;
                }
            }
            i += 1;
        }
        if out.last().is_none_or(|p| p.truncate() != to.truncate()) {
            out.push(to);
        }
        // Corners at the navmesh's height there.
        out.iter().map(|p| Vec3::new(p.x, p.y, self.height_at(*p + Vec3::Z * 20.0).unwrap_or(p.z))).collect()
    }

    /// Builds a world from navmesh files already in memory (tests).
    #[cfg(test)]
    fn from_files(files: Vec<NavFile>) -> NavWorld {
        let mut w = NavWorld::new(Path::new("."));
        for (k, f) in files.iter().enumerate() {
            w.insert(Key::Int(k as u32), Some(NavCell::build(f)));
        }
        w.join_cells();
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::nav::NavTri;

    /// An L of 100-unit squares (two triangles each): up the x = 0 column from y 0 to 400,
    /// then east along y 300..400 to x 400. Triangle ids are their order.
    fn ell() -> NavFile {
        let squares: Vec<(f32, f32)> = vec![(0.0, 0.0), (0.0, 100.0), (0.0, 200.0), (0.0, 300.0), (100.0, 300.0), (200.0, 300.0), (300.0, 300.0)];
        let mut f = NavFile::default();
        let mut vid: HashMap<(i32, i32), u16> = HashMap::new();
        let mut v = |f: &mut NavFile, x: f32, y: f32| -> u16 {
            *vid.entry((x as i32, y as i32)).or_insert_with(|| {
                f.vertices.push([x, y, 10.0]);
                (f.vertices.len() - 1) as u16
            })
        };
        for &(x, y) in &squares {
            let (a, b, c, d) = (v(&mut f, x, y), v(&mut f, x + 100.0, y), v(&mut f, x + 100.0, y + 100.0), v(&mut f, x, y + 100.0));
            let n = f.tris.len() as u32;
            f.tris.push(NavTri { id: n, v: [a, b, c], next: [NONE; 3], flags: 0 });
            f.tris.push(NavTri { id: n + 1, v: [a, c, d], next: [NONE; 3], flags: 0 });
        }
        // Join triangles that share an edge.
        let edges: Vec<[(u16, u16); 3]> = f.tris.iter().map(|t| [(t.v[0], t.v[1]), (t.v[1], t.v[2]), (t.v[2], t.v[0])]).collect();
        for i in 0..f.tris.len() {
            for k in 0..3 {
                let (a, b) = edges[i][k];
                for (j, e) in edges.iter().enumerate() {
                    if j != i && e.iter().any(|&(c, d)| (c == a && d == b) || (c == b && d == a)) {
                        f.tris[i].next[k] = j as u32;
                    }
                }
            }
        }
        f
    }

    #[test]
    fn finds_the_triangle_and_height() {
        let w = NavWorld::from_files(vec![ell()]);
        assert!(w.tri_at(Vec3::new(50.0, 50.0, 10.0)).is_some());
        assert_eq!(w.tri_at(Vec3::new(250.0, 50.0, 10.0)), None, "outside the L");
        assert_eq!(w.tri_at(Vec3::new(50.0, 50.0, 500.0)), None, "far above");
        assert!((w.height_at(Vec3::new(50.0, 350.0, 30.0)).unwrap() - 10.0).abs() < 1e-3);
    }

    #[test]
    fn the_path_turns_at_the_inner_corner() {
        let w = NavWorld::from_files(vec![ell()]);
        let p = w.path(Vec3::new(50.0, 20.0, 10.0), Vec3::new(380.0, 350.0, 10.0)).expect("a path");
        // One corner, the L's inner corner (100, 300), then the goal.
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].truncate().distance(Vec2::new(100.0, 300.0)) < 1e-3, "{p:?}");
        assert!(p[1].truncate().distance(Vec2::new(380.0, 350.0)) < 1e-3);
    }

    #[test]
    fn straight_where_it_can() {
        let w = NavWorld::from_files(vec![ell()]);
        let p = w.path(Vec3::new(50.0, 20.0, 10.0), Vec3::new(60.0, 380.0, 10.0)).expect("a path");
        assert_eq!(p.len(), 1, "{p:?}");
    }

    #[test]
    fn footing_and_cover_edges() {
        let mut f = ell();
        // Edge 1 of triangle 0 (b to c: x = 100, y 0 to 100) has a wall beyond it.
        f.tris[0].flags = COVER_EDGE[1];
        let w = NavWorld::from_files(vec![f]);
        assert_eq!(w.footing(Vec3::new(50.0, 50.0, 12.0), 1.0), Some(Vec3::new(50.0, 50.0, 10.0)));
        let p = w.footing(Vec3::new(120.0, 50.0, 10.0), 30.0).expect("the edge beside it");
        assert!((p - Vec3::new(100.0, 50.0, 10.0)).length() < 1e-3, "{p}");
        assert_eq!(w.footing(Vec3::new(150.0, 50.0, 10.0), 30.0), None);
        let c = w.cover_edges(Vec3::new(50.0, 50.0, 10.0), 200.0);
        assert_eq!(c.len(), 1);
        assert!((c[0].out - Vec2::X).length() < 1e-3, "out of the navmesh: {:?}", c[0]);
        assert!(w.cover_edges(Vec3::new(50.0, 350.0, 10.0), 200.0).is_empty());
    }

    #[test]
    fn no_path_off_the_mesh() {
        let w = NavWorld::from_files(vec![ell()]);
        assert!(w.path(Vec3::new(250.0, 50.0, 10.0), Vec3::new(50.0, 50.0, 10.0)).is_none());
    }

    #[test]
    fn one_a_step_off_the_mesh_still_finds_its_way() {
        let nav = NavWorld::from_files(vec![ell()]);
        let way = nav.path(Vec3::new(-6.0, 50.0, 10.0), Vec3::new(390.0, 350.0, 10.0)).expect("a way");
        assert_eq!(way[0], Vec3::new(0.0, 50.0, 10.0), "back onto it first");
        assert_eq!(*way.last().unwrap(), Vec3::new(390.0, 350.0, 10.0));
        let way = nav.path(Vec3::new(50.0, 50.0, 10.0), Vec3::new(50.0, 430.0, 10.0)).expect("a way");
        assert_eq!(*way.last().unwrap(), Vec3::new(50.0, 400.0, 10.0), "to the walkable point nearest the goal");
    }

    /// The search as it was before 2026-12-24, by hash maps: what the quick one must find.
    fn plain_astar(w: &NavWorld, start: u32, goal: u32, to: Vec3) -> Option<Vec<u32>> {
        #[derive(PartialEq)]
        struct Open(f32, u32);
        impl Eq for Open {}
        impl PartialOrd for Open {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Open {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let mut open = BinaryHeap::new();
        let mut came: HashMap<u32, u32> = HashMap::new();
        let mut cost: HashMap<u32, f32> = HashMap::new();
        cost.insert(start, 0.0);
        open.push(Open(0.0, start));
        let mut opened = 0;
        while let Some(Open(_, cur)) = open.pop() {
            if cur == goal {
                let mut out = vec![goal];
                let mut c = goal;
                while let Some(&p) = came.get(&c) {
                    out.push(p);
                    c = p;
                }
                out.reverse();
                return Some(out);
            }
            opened += 1;
            if opened > MAX_OPEN {
                return None;
            }
            let Some(t) = w.tri(cur) else { continue };
            let g = cost[&cur];
            for &n in &t.next {
                if n == NONE {
                    continue;
                }
                let Some(nt) = w.tri(n) else { continue };
                let ng = g + t.centre.distance(nt.centre);
                if cost.get(&n).is_none_or(|&c| ng < c) {
                    cost.insert(n, ng);
                    came.insert(n, cur);
                    open.push(Open(ng + nt.centre.distance(to), n));
                }
            }
        }
        None
    }

    #[test]
    fn what_nothing_joins_has_no_way_and_cells_join_over_their_border() {
        // Two Ls apart: no way; the second joined to the first's end: one.
        let mut far = ell();
        let n = far.tris.len() as u32;
        for v in &mut far.vertices { v[0] += 400.0; v[1] += 300.0; }
        for t in &mut far.tris { t.id += n; for k in &mut t.next { if *k != NONE { *k += n } } }
        let (from, to) = (Vec3::new(50.0, 50.0, 10.0), Vec3::new(450.0, 650.0, 10.0));
        let w = NavWorld::from_files(vec![ell(), far.clone()]);
        assert!(w.island(0) != w.island(n) && w.path(from, to).is_none());
        let mut near = ell();
        let edge = |t: &[u32; 3]| t.iter().position(|x| *x == NONE).unwrap();
        let k = edge(&near.tris[n as usize - 2].next);
        near.tris[n as usize - 2].next[k] = n + 1;
        let k = edge(&far.tris[1].next);
        far.tris[1].next[k] = n - 2;
        let w = NavWorld::from_files(vec![near, far]);
        assert_eq!(w.island(0), w.island(n));
        assert!(w.path(from, to).is_some());
    }

    /// On the cooked navmeshes (`NVV_COOKED`): the quick search's ways are the plain one's, and
    /// what both take.
    #[test]
    #[ignore = "needs the cooked game"]
    fn the_quick_search_finds_the_plain_ones_ways() {
        let dir = std::env::var("NVV_COOKED").expect("NVV_COOKED");
        for (what, place, at) in [("the Strip", Place::Exterior(0x13B308), Vec3::new(-640.0, 2560.0, 1010.0)), ("Goodsprings", Place::Exterior(0xDA726), Vec3::new(-67000.0, 3000.0, 8400.0)), ("the Tops", Place::Interior(0x10D2D4), Vec3::new(4609.0, 2808.0, 8064.0))] {
            let mut w = NavWorld::new(Path::new(&dir));
            w.sync = true;
            w.update(place, at, &|f| f());
            let mut ids: Vec<u32> = w.index.keys().copied().collect();
            ids.sort();
            assert!(!ids.is_empty(), "{what}");
            let (mut found, mut none, mut apart, mut quick, mut plain) = (0, 0, 0, [0.0f64; 2], [0.0f64; 2]);
            let mut x = 12345u32;
            let mut pick = || { x = x.wrapping_mul(1664525).wrapping_add(1013904223); ids[(x >> 8) as usize % ids.len()] };
            for _ in 0..600 {
                let (a, b) = (pick(), pick());
                let to = w.tri(b).unwrap().centre;
                let t = std::time::Instant::now();
                let q = w.astar(a, b, to);
                let tq = t.elapsed().as_secs_f64();
                let t = std::time::Instant::now();
                let p = plain_astar(&w, a, b, to);
                let tp = t.elapsed().as_secs_f64();
                assert_eq!(q, p, "{what} {a} {b}");
                let k = q.is_none() as usize;
                quick[k] += tq;
                plain[k] += tp;
                if q.is_some() { found += 1 } else { none += 1; apart += (w.island(a) != w.island(b)) as u32 }
            }
            let us = |s: f64, n: u32| s * 1e6 / n.max(1) as f64;
            println!("{what}: {} triangles, {found} ways {:.0} us (was {:.0}), {none} without {:.1} us (was {:.0}), {apart} known apart", ids.len(), us(quick[0], found), us(plain[0], found), us(quick[1], none), us(plain[1], none));
        }
    }
}
