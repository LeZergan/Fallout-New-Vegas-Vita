// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Solid surfaces that lie on others: a rug on a floor, a road on the ground. The original's are
//! a tenth of a unit off what they lie on; cooked places are whole halves of a unit, which leaves
//! many in the very plane of it, and the two flashed through one another as the view moved (the
//! Lucky 38's rugs, the user's play of 2026-12-24). Which they are is found once on the PC from the
//! cooked cells ([`find`]) and kept in one text file ([`FILE`]); the renderer lifts them as it
//! does decals (`LIFT` in its shader), by [`Batch::lies`](crate::Batch::lies) steps. Cut-outs and
//! blended pieces (stains, signs, litter) lie one step off by themselves; those on a rug or a road
//! that is lifted are in the list too, a step over it: level with it they flashed (the Strip's and
//! Freeside's streets, the user's play of 2026-12-26).

use crate::{worldpak, AlphaKind, Batch, CookedCell, Tier, POS_SCALE, VERTEX_BYTES};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// `<cell file's name> <its number of batches> <batch>:<steps> ...`, a line for each cell with any.
pub const FILE: &str = "lying.txt";
/// Which cells [`FILE`] was made from, and by which making of this: the next packing of the same cells need not look
/// again (it takes minutes). In the cooker's own folder.
const MADE_OF: &str = "_work/lying-of.txt";
/// One more when [`find`] finds otherwise than before.
const MAKING: u32 = 2;
/// The most steps one is lifted by: what lies on what lies on a floor is two.
pub const MOST: u8 = 4;
/// Surfaces are compared at points so far apart, units: a room's, whose walls have strips a hand wide in
/// one plane (Vault 21's), and the open country's, four times as fast.
const FINE: f32 = 4.0;
const GRID: f32 = 8.0;
/// As near as this along the axis they face, two surfaces are in one plane: the rounding of one step.
const NEAR: f32 = 0.26;
/// Fewer points shared than these are an edge or a corner.
const FINE_SHARED: f32 = 6.0;
const SHARED: f32 = 4.0;

/// The side of the squares nearness is looked up in first, in points.
const SQUARE: i32 = 4;

/// Two batches in one plane: how much they share, and how far `a` is before `b`, summed over the points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    pub a: usize,
    pub b: usize,
    pub shared: f32,
    points: f32,
    ahead: f32,
}

fn corner(vertices: &[u8], i: u16) -> [f32; 3] {
    let at = i as usize * VERTEX_BYTES;
    std::array::from_fn(|k| i16::from_le_bytes([vertices[at + k * 2], vertices[at + k * 2 + 1]]) as f32 * POS_SCALE)
}

/// What is drawn over what by itself: solid surfaces, what is cut out, what is blended.
fn rank(a: AlphaKind) -> u8 {
    match a {
        AlphaKind::Opaque => 0,
        AlphaKind::Test => 1,
        _ => 2,
    }
}

/// The pairs of batches of a cell that share a plane, and each batch's whole surface. The ground's
/// blended layers are left out: they are half a step over the ground, under all else.
pub fn pairs(c: &CookedCell, room: bool) -> (Vec<Pair>, Vec<f32>) {
    let (grid, least) = if room { (FINE, FINE_SHARED) } else { (GRID, SHARED) };
    // (axis, place on the grid and batch in one number, how high there, the way it faces): a cell has
    // millions, so they are sorted as numbers.
    let mut at: Vec<(u64, f32, [f32; 3])> = Vec::new();
    let place = |axis: usize, iu: i32, iw: i32, k: usize| (axis as u64) << 62 | ((iu + (1 << 19)) as u64 & 0xF_FFFF) << 42 | ((iw + (1 << 19)) as u64 & 0xF_FFFF) << 22 | k as u64;
    let mut surface = vec![0.0f32; c.batches.len()];
    // Where the batches are at all, in squares of [`SQUARE`] points a side: (batch, from, to along the axis). Points of a
    // triangle are taken only where another batch comes as near as this, which leaves few of them.
    let mut near: HashMap<(usize, i32, i32), Vec<(usize, f32, f32)>> = HashMap::new();
    let mut triangles: Vec<(usize, usize, [[f32; 3]; 3], [f32; 3])> = Vec::new();
    let span = |t: &[[f32; 3]; 3], k: usize| ((t[0][k].min(t[1][k]).min(t[2][k]) / grid - 0.5).ceil() as i32, (t[0][k].max(t[1][k]).max(t[2][k]) / grid - 0.5).floor() as i32);
    let heights = |t: &[[f32; 3]; 3], k: usize| (t[0][k].min(t[1][k]).min(t[2][k]), t[0][k].max(t[1][k]).max(t[2][k]));
    for (k, b) in c.batches.iter().enumerate().filter(|(_, b)| b.tier != Tier::TerrainLayer) {
        let p = &c.pages[b.page as usize];
        let first = b.lods[0];
        for t in p.indices[first.first as usize..][..first.count as usize].chunks_exact(3) {
            let [p0, p1, p2] = [t[0], t[1], t[2]].map(|i| corner(&p.vertices, i));
            let (e, f): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| p1[i] - p0[i]), std::array::from_fn(|i| p2[i] - p0[i]));
            let n = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]];
            let l = n.iter().map(|x| x * x).sum::<f32>().sqrt();
            if l < 1.0 {
                continue;
            }
            surface[k] += l * 0.5;
            let n = n.map(|x| x / l);
            let axis = (0..3).max_by(|i, j| n[*i].abs().total_cmp(&n[*j].abs())).unwrap_or(2);
            let t = [p0, p1, p2];
            let ((u0, u1), (w0, w1)) = (span(&t, (axis + 1) % 3), span(&t, (axis + 2) % 3));
            if u0 > u1 || w0 > w1 {
                continue;
            }
            let (lo, hi) = heights(&t, axis);
            for iu in u0.div_euclid(SQUARE)..=u1.div_euclid(SQUARE) {
                for iw in w0.div_euclid(SQUARE)..=w1.div_euclid(SQUARE) {
                    let l = near.entry((axis, iu, iw)).or_default();
                    match l.last_mut().filter(|e| e.0 == k) {
                        Some(e) => (e.1, e.2) = (e.1.min(lo), e.2.max(hi)),
                        None => l.push((k, lo, hi)),
                    }
                }
            }
            triangles.push((k, axis, t, n));
        }
    }
    for (k, axis, t, n) in triangles {
        let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
        let ((u0, u1), (w0, w1)) = (span(&t, u), span(&t, w));
        let (lo, hi) = heights(&t, axis);
        let [p0, p1, p2] = t;
        // (The height at a point is worked out, and may lie a hair outside the corners'.)
        let met = |su: i32, sw: i32| near.get(&(axis, su, sw)).is_some_and(|l| l.iter().any(|e| e.0 != k && e.1 <= hi + 2.0 * NEAR && e.2 >= lo - 2.0 * NEAR));
        for su in u0.div_euclid(SQUARE)..=u1.div_euclid(SQUARE) {
            for sw in w0.div_euclid(SQUARE)..=w1.div_euclid(SQUARE) {
                if !met(su, sw) {
                    continue;
                }
                for iu in u0.max(su * SQUARE)..=u1.min(su * SQUARE + SQUARE - 1) {
                    for iw in w0.max(sw * SQUARE)..=w1.min(sw * SQUARE + SQUARE - 1) {
                        let (x, y) = ((iu as f32 + 0.5) * grid, (iw as f32 + 0.5) * grid);
                        let side = |p: [f32; 3], q: [f32; 3]| (q[u] - p[u]) * (y - p[w]) - (q[w] - p[w]) * (x - p[u]);
                        let s = [side(p0, p1), side(p1, p2), side(p2, p0)];
                        // Inside, not on an edge: the land's pieces meet along lines through these
                        // points, lie on nothing, and were lifted level with their own layers.
                        if s.iter().all(|s| *s > 0.0) || s.iter().all(|s| *s < 0.0) {
                            at.push((place(axis, iu, iw, k), p0[axis] - (n[u] * (x - p0[u]) + n[w] * (y - p0[w])) / n[axis], n));
                        }
                    }
                }
            }
        }
    }
    // By the way they face too: level points came in any order, and with it which of two lay on top.
    at.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| (0..3).map(|k| a.2[k].total_cmp(&b.2[k])).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)));
    let mut found: HashMap<(u32, u32), (f32, f32)> = HashMap::new();
    for l in at.chunk_by(|a, b| a.0 >> 22 == b.0 >> 22) {
        // One batch alone there lies on nothing.
        if l[0].0 == l[l.len() - 1].0 {
            continue;
        }
        let batch = |p: &(u64, f32, [f32; 3])| (p.0 & 0x3F_FFFF) as u32;
        let mut met: Vec<(u32, u32)> = Vec::new();
        for (i, p) in l.iter().enumerate() {
            for q in &l[i + 1..] {
                if p.0 == q.0 || (p.1 - q.1).abs() > NEAR {
                    continue;
                }
                let alike = (0..3).map(|k| p.2[k] * q.2[k]).sum::<f32>();
                let two = (batch(p), batch(q));
                if alike < 0.995 || met.contains(&two) {
                    continue;
                }
                met.push(two);
                let f = found.entry(two).or_default();
                f.0 += grid * grid;
                f.1 += (p.1 - q.1) * p.2[(l[0].0 >> 62) as usize].signum();
            }
        }
    }
    let mut out: Vec<Pair> = found.into_iter().filter(|(_, f)| f.0 >= least * grid * grid).map(|((a, b), f)| Pair { a: a as usize, b: b as usize, shared: f.0, points: f.0 / (grid * grid), ahead: f.1 }).collect();
    out.sort_unstable_by_key(|p| (p.a, p.b));
    (out, surface)
}

/// The batches of a cell that lie on others, and by how many steps to lift each.
pub fn find(c: &CookedCell, room: bool) -> Vec<(u16, u8)> {
    let (pairs, surface) = pairs(c, room);
    // The ground is under everything. Else what is before the other by its places; where those say
    // nothing, the one whose texture covers less of the cell lies on the other.
    let mut covers: HashMap<u16, f32> = HashMap::new();
    for (b, s) in c.batches.iter().zip(&surface) {
        *covers.entry(b.texture).or_default() += s;
    }
    let ground = |b: &Batch| b.tier == Tier::TerrainBase;
    let over: Vec<(usize, usize)> = pairs
        .iter()
        .filter(|p| {
            let (a, b) = (&c.batches[p.a], &c.batches[p.b]);
            // Two of the ground's, or two that leave no depth, do not fight. One texture on
            // itself is parted below.
            a.texture != b.texture && !(ground(a) && ground(b)) && !(rank(a.alpha) == 2 && rank(b.alpha) == 2)
        })
        .map(|p| {
            let (a, b) = (&c.batches[p.a], &c.batches[p.b]);
            let mean = p.ahead / p.points;
            let a_over = if ground(a) != ground(b) {
                ground(b)
            } else if rank(a.alpha) != rank(b.alpha) {
                rank(a.alpha) > rank(b.alpha)
            } else if mean.abs() > 0.02 {
                mean > 0.0
            } else {
                (covers[&a.texture], a.texture) < (covers[&b.texture], b.texture)
            };
            if a_over { (p.a, p.b) } else { (p.b, p.a) }
        })
        .collect();
    // Pieces of one texture that share a plane, a street's slabs laid over each other: their
    // light and their places in the texture differ, and they flashed over one another. Either
    // may be on top, always the same one.
    let alike: Vec<(usize, usize)> = pairs
        .iter()
        .filter(|p| {
            let (a, b) = (&c.batches[p.a], &c.batches[p.b]);
            a.texture == b.texture && !(ground(a) && ground(b)) && !(rank(a.alpha) == 2 && rank(b.alpha) == 2)
        })
        .map(|p| (p.a.min(p.b), p.a.max(p.b)))
        .collect();
    let own: Vec<u8> = c.batches.iter().map(|b| u8::from(rank(b.alpha) > 0)).collect();
    let mut steps = own.clone();
    for _ in 0..MOST {
        for &(a, b) in &alike {
            if steps[a] == steps[b] {
                steps[b] = (steps[b] + 1).min(MOST);
            }
        }
        for &(a, b) in &over {
            steps[a] = steps[a].max((steps[b] + 1).min(MOST));
        }
    }
    steps.iter().enumerate().filter(|(i, s)| **s > own[*i]).map(|(i, s)| (i as u16, *s)).collect()
}

/// Every cooked cell there is: the rooms, and the worldspaces' cells.
pub fn cells(cooked: &Path) -> Vec<PathBuf> {
    let rooms = std::fs::read_to_string(cooked.join("interiors/interiors.txt")).ok().and_then(|t| crate::interiors::InteriorData::read(&t).ok());
    let mut out: Vec<PathBuf> = rooms.iter().flat_map(|d| &d.interiors).map(|i| worldpak::interior_files(cooked, i.cell)[0].clone()).collect();
    // The pack knows its files by hash alone: every place there can be is asked for.
    for w in crate::worlds::load(cooked) {
        out.extend((-64..64).flat_map(|x| (-64..64).map(move |y| (x, y))).map(|g| crate::cell_path(cooked, crate::EXTERIOR_DIR, w.id, g)));
    }
    out.retain(|p| !worldpak::lacks(cooked, p));
    out.sort();
    out.dedup();
    out
}

/// The world's pack as it is now, for [`MADE_OF`]; None where cells lie beside it, or over another cook.
fn made_of(cooked: &Path) -> Option<String> {
    let sum = |b: &[u8]| crate::voice_times::checksum(b);
    let names = |d: &str| -> Vec<std::fs::DirEntry> { std::fs::read_dir(cooked.join(d)).into_iter().flatten().flatten().collect() };
    let is_cell = |e: &std::fs::DirEntry| e.path().extension().is_some_and(|x| x == "nvc");
    if std::env::var_os(crate::texpak::UNDER_ENV).is_some() || names("interiors").iter().any(is_cell) || names(crate::EXTERIOR_DIR).iter().any(|s| names(&format!("{}/{}", crate::EXTERIOR_DIR, s.file_name().to_string_lossy())).iter().any(is_cell)) {
        return None;
    }
    let mut parts = Vec::new();
    for e in names("world").into_iter().filter(|e| e.file_name().to_string_lossy().starts_with("world.")) {
        let m = e.metadata().ok()?;
        let time = m.modified().ok()?.duration_since(std::time::SystemTime::UNIX_EPOCH).ok()?.as_nanos();
        parts.push(format!("{} {} {time}\n", e.file_name().to_string_lossy(), m.len()));
    }
    parts.sort();
    let list = std::fs::read(cooked.join(FILE)).ok()?;
    let rooms = std::fs::read(cooked.join("interiors/interiors.txt")).unwrap_or_default();
    (!parts.is_empty()).then(|| format!("making {MAKING}\nlist {:x} rooms {:x}\n{}", sum(&list), sum(&rooms), parts.concat()))
}

/// The list's line for one cell, None when nothing in it lies on anything. `room`: an interior.
pub fn line(path: &Path, c: &CookedCell, room: bool) -> Option<String> {
    let found = find(c, room);
    let list: String = found.iter().map(|(i, s)| format!(" {i}:{s}")).collect();
    (!found.is_empty()).then(|| format!("{} {}{list}\n", path.file_name().unwrap_or_default().to_string_lossy(), c.batches.len()))
}

/// Below the cooker's own folder: the single cells [`FILE`] was made of while they were baked.
const LOOSE_OF: &str = "_work/lying-loose.txt";

/// The cells of a new cook as they lie singly, before they are packed; None for a cook that has a pack already, or
/// one over another.
fn loose(cooked: &Path) -> Option<String> {
    if std::env::var_os(crate::texpak::UNDER_ENV).is_some() || cooked.join("world/world.idx").is_file() {
        return None;
    }
    let mut all = format!("making {MAKING}\n");
    for p in cells(cooked) {
        let Ok(m) = std::fs::metadata(&p) else { continue };
        let time = m.modified().ok()?.duration_since(std::time::SystemTime::UNIX_EPOCH).ok()?.as_nanos();
        all += &format!("{} {} {time}\n", p.file_name()?.to_string_lossy(), m.len());
    }
    Some(format!("{:x}", crate::voice_times::checksum(all.as_bytes())))
}

/// Writes [`FILE`] from the lines of every cell of a new cook ([`line`]). Nothing where that is not one: the packing
/// finds them then.
pub fn keep(cooked: &Path, mut lines: Vec<String>) -> std::io::Result<()> {
    let note = cooked.join(LOOSE_OF);
    let _ = std::fs::remove_file(&note);
    let Some(now) = loose(cooked) else { return Ok(()) };
    lines.sort();
    std::fs::write(cooked.join(FILE), lines.concat())?;
    std::fs::create_dir_all(cooked.join("_work"))?;
    std::fs::write(note, now)
}

/// Whether [`FILE`] is of the single cells there now, before they are packed.
pub fn known(cooked: &Path) -> bool {
    std::fs::read_to_string(cooked.join(LOOSE_OF)).is_ok_and(|was| loose(cooked).is_some_and(|now| was == now)) && cooked.join(FILE).is_file()
}

/// Those cells are packed now, and the list is still theirs.
pub fn packed(cooked: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_file(cooked.join(LOOSE_OF));
    match made_of(cooked) {
        Some(now) => std::fs::write(cooked.join(MADE_OF), now),
        None => Ok(()),
    }
}

/// Finds what lies on what in every cell and writes [`FILE`]: cells, and batches to lift. Nothing is done
/// where it was made of the same cells before.
pub fn write(cooked: &Path) -> std::io::Result<(usize, usize)> {
    let note = cooked.join(MADE_OF);
    if made_of(cooked).is_some_and(|now| std::fs::read_to_string(&note).is_ok_and(|was| was == now)) {
        let lists = read(&std::fs::read_to_string(cooked.join(FILE))?);
        return Ok((lists.len(), lists.values().map(|l| l.1.len()).sum()));
    }
    let next = Mutex::new(cells(cooked).into_iter());
    let lines = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            s.spawn(|| loop {
                let Some(path) = next.lock().unwrap_or_else(|e| e.into_inner()).next() else { break };
                let Some(c) = worldpak::read(cooked, &path).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
                if let Some(l) = line(&path, &c, path.parent().is_some_and(|p| p.ends_with("interiors"))) {
                    let found = l.split(' ').count() - 2;
                    lines.lock().unwrap_or_else(|e| e.into_inner()).push((l, found));
                }
            });
        }
    });
    let mut lines = lines.into_inner().unwrap_or_else(|e| e.into_inner());
    // Mods over the plain game's cook: its lines for the cells they leave as they are.
    if let Some(under) = std::env::var_os(crate::texpak::UNDER_ENV) {
        let own: std::collections::HashSet<String> = cells(cooked).iter().filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned())).collect();
        lines.extend(kept(Path::new(&under), &own));
    }
    lines.sort();
    std::fs::write(cooked.join(FILE), lines.iter().map(|l| l.0.as_str()).collect::<String>())?;
    if let Some(now) = made_of(cooked) {
        std::fs::create_dir_all(cooked.join("_work"))?;
        std::fs::write(note, now)?;
    }
    Ok((lines.len(), lines.iter().map(|l| l.1).sum()))
}

/// The lines of the plain cook in `under`, single files or packed, for the cells not in `own`.
fn kept(under: &Path, own: &std::collections::HashSet<String>) -> Vec<(String, usize)> {
    crate::datapack::mount(under);
    let was = crate::files::read_to_string(under.join(FILE)).unwrap_or_default();
    was.lines().filter(|l| !own.contains(l.split(' ').next().unwrap_or_default())).map(|l| (format!("{l}\n"), 0)).collect()
}

type Lists = HashMap<String, (usize, Vec<(u16, u8)>)>;

fn read(text: &str) -> Lists {
    let line = |l: &str| {
        let mut f = l.split_ascii_whitespace();
        let (name, batches) = (f.next()?.to_string(), f.next()?.parse().ok()?);
        let list = f.map(|e| e.split_once(':').and_then(|(i, s)| Some((i.parse().ok()?, s.parse::<u8>().ok()?.min(MOST))))).collect::<Option<_>>()?;
        Some((name, (batches, list)))
    };
    text.lines().filter_map(line).collect()
}

/// Marks what lies on what in a cell read from `path` ([`Batch::lies`]). The list is read once, by
/// the loader that asks first; without one, or for a cell cooked otherwise since, nothing is marked.
pub fn mark(cooked: &Path, path: &Path, batches: &mut [Batch]) {
    static LISTS: OnceLock<Lists> = OnceLock::new();
    let lists = LISTS.get_or_init(|| read(&crate::files::read_to_string(cooked.join(FILE)).unwrap_or_default()));
    if let Some((_, list)) = path.file_name().and_then(|n| n.to_str()).and_then(|n| lists.get(n)).filter(|l| l.0 == batches.len()) {
        lift(list, batches);
    }
}

fn lift(list: &[(u16, u8)], batches: &mut [Batch]) {
    for &(i, steps) in list {
        // The ground lies on nothing. Lists made before 2026-12-26 have it where its pieces only
        // meet: lifted over its own layers it showed bare, in squares with straight, hard edges
        // (the user's play, 2026-12-27).
        if let Some(b) = batches.get_mut(i as usize).filter(|b| !matches!(b.tier, Tier::TerrainBase | Tier::TerrainLayer)) {
            b.lies = steps;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pack_vertex, Page, Span};

    /// Level squares: (texture, half the side, height, tier).
    fn cell(squares: &[(u16, f32, f32, Tier)]) -> CookedCell {
        let mut c = CookedCell { pages: vec![Page::default()], ..Default::default() };
        for &(texture, h, z, tier) in squares {
            let p = &mut c.pages[0];
            let (v, first) = ((p.vertices.len() / VERTEX_BYTES) as u16, p.indices.len() as u32);
            for (x, y) in [(-h, -h), (h, -h), (h, h), (-h, h)] {
                pack_vertex(&mut p.vertices, [x, y, z], [0.0, 0.0, 1.0], [0.0; 2], 0, [255; 4]);
            }
            p.indices.extend([0, 1, 2, 0, 2, 3].map(|i| v + i));
            c.batches.push(Batch {
                texture,
                alpha: AlphaKind::Opaque,
                alpha_ref: 0,
                tier,
                cell: 0,
                two_sided: false,
                unlit: false,
                emit: 0,
                lies: 0,
                uv_exp: 0,
                center: [0.0, 0.0, z],
                radius: h * 1.5,
                page: 0,
                lods: [Span { first, count: 6 }; 4],
            });
        }
        c
    }

    #[test]
    fn an_old_list_does_not_lift_the_ground_over_its_own_layers() {
        use Tier::*;
        let mut c = cell(&[(0, 512.0, 10.0, TerrainBase), (1, 512.0, 10.0, TerrainLayer), (2, 100.0, 10.0, Large)]);
        lift(&read("a.nvc 3 0:1 1:2 2:1\n")["a.nvc"].1, &mut c.batches);
        assert_eq!(c.batches.iter().map(|b| b.lies).collect::<Vec<_>>(), [0, 0, 1]);
    }

    #[test]
    fn a_rug_is_lifted_off_the_floor_it_shares_a_plane_with() {
        use Tier::*;
        // A tenth of a unit over the floor the cook leaves it in the floor's plane.
        assert_eq!(find(&cell(&[(0, 512.0, 10.0, Large), (1, 100.0, 10.1, Small)]), false), [(1, 1)]);
        assert_eq!(find(&cell(&[(1, 100.0, 10.1, Small), (0, 512.0, 10.0, Large)]), false), [(0, 1)]);
        // Half a unit over it the depth keeps them apart; a table is no rug.
        assert!(find(&cell(&[(0, 512.0, 10.0, Large), (1, 100.0, 10.5, Small)]), false).is_empty());
        // Two slabs of one texture, one over the other's edge.
        assert_eq!(find(&cell(&[(0, 512.0, 10.0, Large), (0, 100.0, 10.0, Large)]), false), [(1, 1)]);
        // A mat on the rug, and a road wider than the ground it is on.
        assert_eq!(find(&cell(&[(0, 512.0, 10.0, Large), (1, 100.0, 10.0, Small), (2, 40.0, 10.0, Small)]), false), [(1, 1), (2, 2)]);
        assert_eq!(find(&cell(&[(0, 100.0, 10.0, TerrainBase), (1, 512.0, 10.0, Large)]), false), [(1, 1)]);
    }

    #[test]
    fn the_same_cells_are_not_looked_at_twice() {
        let d = std::env::temp_dir().join(format!("nvv_lying_twice_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("world")).unwrap();
        std::fs::write(d.join("world/world.idx"), "one").unwrap();
        assert_eq!(write(&d).unwrap(), (0, 0));
        // What it found is what it says without looking: here a list nobody found, and its note.
        std::fs::write(d.join(FILE), "a.nvc 3 1:1 2:2\n").unwrap();
        std::fs::write(d.join(MADE_OF), made_of(&d).unwrap()).unwrap();
        assert_eq!(write(&d).unwrap(), (1, 2));
        // Another world, or a cell beside it: looked at again.
        std::fs::write(d.join("world/world.000"), "more").unwrap();
        assert_eq!(write(&d).unwrap(), (0, 0));
        std::fs::create_dir_all(d.join("exterior/0_0")).unwrap();
        std::fs::write(d.join("exterior/0_0/x.nvc"), "").unwrap();
        assert_eq!(made_of(&d), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_stain_lies_on_the_rug_it_is_on_and_the_ground_on_nothing() {
        use Tier::*;
        let mut c = cell(&[(0, 512.0, 10.0, Large), (1, 100.0, 10.0, Small), (2, 40.0, 10.0, Small), (3, 40.0, 10.0, Small)]);
        (c.batches[2].alpha, c.batches[3].alpha) = (AlphaKind::Test, AlphaKind::Blend);
        assert_eq!(find(&c, false), [(1, 1), (2, 2), (3, 3)]);
        // On the bare floor they lie as they do by themselves.
        let mut c = cell(&[(0, 512.0, 10.0, Large), (2, 40.0, 10.0, Small)]);
        c.batches[1].alpha = AlphaKind::Test;
        assert!(find(&c, false).is_empty());
        // The ground's pieces and layers: none is lifted, whatever they share.
        assert!(find(&cell(&[(0, 512.0, 10.0, TerrainBase), (1, 100.0, 10.0, TerrainBase), (2, 300.0, 10.0, TerrainLayer)]), false).is_empty());
    }

    #[test]
    fn the_plain_cooks_lines_are_kept_from_its_pack_too() {
        let d = std::env::temp_dir().join(format!("nvv-lying-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let own = std::collections::HashSet::from(["B.nvc".to_string()]);
        for packed in [false, true] {
            let dir = d.join(if packed { "packed" } else { "single" });
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(FILE), "A.nvc 3 1:1\nB.nvc 2 1:1\n").unwrap();
            if packed {
                crate::datapack::write(&dir, &dir, true).unwrap().unwrap();
                assert!(!dir.join(FILE).exists());
            }
            assert_eq!(kept(&dir, &own), [("A.nvc 3 1:1\n".to_string(), 0)]);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_list_is_only_for_the_cell_it_was_made_of() {
        let l = read("A.nvc 3 1:1 2:9\nbroken\nB.nvc 2 x\n");
        assert_eq!(l.len(), 1);
        assert_eq!(l["A.nvc"], (3, vec![(1, 1), (2, MOST)]), "no more than {MOST}");
    }

    /// [`pairs`] without its first look at where anything is near: every point of every triangle, as it was written first.
    fn every_point(c: &CookedCell, room: bool) -> (Vec<Pair>, Vec<f32>) {
        let (grid, least) = if room { (FINE, FINE_SHARED) } else { (GRID, SHARED) };
        // (axis, place on the grid and batch in one number, how high there, the way it faces): a cell has
        // millions, so they are sorted as numbers.
        let mut at: Vec<(u64, f32, [f32; 3])> = Vec::new();
        let place = |axis: usize, iu: i32, iw: i32, k: usize| (axis as u64) << 62 | ((iu + (1 << 19)) as u64 & 0xF_FFFF) << 42 | ((iw + (1 << 19)) as u64 & 0xF_FFFF) << 22 | k as u64;
        let mut surface = vec![0.0f32; c.batches.len()];
        for (k, b) in c.batches.iter().enumerate().filter(|(_, b)| b.tier != Tier::TerrainLayer) {
            let p = &c.pages[b.page as usize];
            let span = b.lods[0];
            for t in p.indices[span.first as usize..][..span.count as usize].chunks_exact(3) {
                let [p0, p1, p2] = [t[0], t[1], t[2]].map(|i| corner(&p.vertices, i));
                let (e, f): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| p1[i] - p0[i]), std::array::from_fn(|i| p2[i] - p0[i]));
                let n = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]];
                let l = n.iter().map(|x| x * x).sum::<f32>().sqrt();
                if l < 1.0 {
                    continue;
                }
                surface[k] += l * 0.5;
                let n = n.map(|x| x / l);
                let axis = (0..3).max_by(|i, j| n[*i].abs().total_cmp(&n[*j].abs())).unwrap_or(2);
                let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
                let from = |k: usize| (p0[k].min(p1[k]).min(p2[k]) / grid - 0.5).ceil() as i32;
                let to = |k: usize| (p0[k].max(p1[k]).max(p2[k]) / grid - 0.5).floor() as i32;
                for iu in from(u)..=to(u) {
                    for iw in from(w)..=to(w) {
                        let (x, y) = ((iu as f32 + 0.5) * grid, (iw as f32 + 0.5) * grid);
                        let side = |p: [f32; 3], q: [f32; 3]| (q[u] - p[u]) * (y - p[w]) - (q[w] - p[w]) * (x - p[u]);
                        let s = [side(p0, p1), side(p1, p2), side(p2, p0)];
                        // Inside, not on an edge: the land's pieces meet along lines through these
                        // points, lie on nothing, and were lifted level with their own layers.
                        if s.iter().all(|s| *s > 0.0) || s.iter().all(|s| *s < 0.0) {
                            at.push((place(axis, iu, iw, k), p0[axis] - (n[u] * (x - p0[u]) + n[w] * (y - p0[w])) / n[axis], n));
                        }
                    }
                }
            }
        }
        // By the way they face too: level points came in any order, and with it which of two lay on top.
        at.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| (0..3).map(|k| a.2[k].total_cmp(&b.2[k])).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)));
        let mut found: HashMap<(u32, u32), (f32, f32)> = HashMap::new();
        for l in at.chunk_by(|a, b| a.0 >> 22 == b.0 >> 22) {
            // One batch alone there lies on nothing.
            if l[0].0 == l[l.len() - 1].0 {
                continue;
            }
            let batch = |p: &(u64, f32, [f32; 3])| (p.0 & 0x3F_FFFF) as u32;
            let mut met: Vec<(u32, u32)> = Vec::new();
            for (i, p) in l.iter().enumerate() {
                for q in &l[i + 1..] {
                    if p.0 == q.0 || (p.1 - q.1).abs() > NEAR {
                        continue;
                    }
                    let alike = (0..3).map(|k| p.2[k] * q.2[k]).sum::<f32>();
                    let two = (batch(p), batch(q));
                    if alike < 0.995 || met.contains(&two) {
                        continue;
                    }
                    met.push(two);
                    let f = found.entry(two).or_default();
                    f.0 += grid * grid;
                    f.1 += (p.1 - q.1) * p.2[(l[0].0 >> 62) as usize].signum();
                }
            }
        }
        let mut out: Vec<Pair> = found.into_iter().filter(|(_, f)| f.0 >= least * grid * grid).map(|((a, b), f)| Pair { a: a as usize, b: b as usize, shared: f.0, points: f.0 / (grid * grid), ahead: f.1 }).collect();
        out.sort_unstable_by_key(|p| (p.a, p.b));
        (out, surface)
    }

    #[test]
    fn looking_only_where_something_is_near_finds_the_same() {
        // Numbers without a library: the same scenes every time.
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for scene in 0..60 {
            let mut c = CookedCell { pages: vec![Page::default()], ..Default::default() };
            for k in 0..14u16 {
                let p = &mut c.pages[0];
                let first = p.indices.len() as u32;
                for _ in 0..3 {
                    // Leaning pieces, walls and floors, some half a step apart and some level.
                    let (axis, h) = (next(3) as usize, 8.0 + next(120) as f32);
                    let at = [next(300) as f32 - 150.0, next(300) as f32 - 150.0, next(6) as f32 * 0.5];
                    let lean = if next(3) == 0 { next(5) as f32 * 0.25 } else { 0.0 };
                    let v = (p.vertices.len() / VERTEX_BYTES) as u16;
                    for (x, y) in [(-h, -h), (h, -h), (h, h), (-h, h)] {
                        let mut q = [0.0f32; 3];
                        (q[(axis + 1) % 3], q[(axis + 2) % 3], q[axis]) = (at[0] + x, at[1] + y, at[2] + lean * x);
                        pack_vertex(&mut p.vertices, q, [0.0, 0.0, 1.0], [0.0; 2], 0, [255; 4]);
                    }
                    p.indices.extend(if next(4) == 0 { [0, 2, 1, 0, 3, 2] } else { [0, 1, 2, 0, 2, 3] }.map(|i| v + i));
                }
                let count = c.pages[0].indices.len() as u32 - first;
                let tier = [Tier::TerrainBase, Tier::TerrainLayer, Tier::Large, Tier::Small][next(4) as usize];
                c.batches.push(Batch { texture: k % 5, tier, lods: [Span { first, count }; 4], ..cell(&[(0, 1.0, 0.0, Tier::Large)]).batches[0].clone() });
            }
            for room in [false, true] {
                let (a, b) = (pairs(&c, room), every_point(&c, room));
                assert_eq!(a.1, b.1, "scene {scene}");
                let plain = |l: &[Pair]| l.iter().map(|p| (p.a, p.b, p.shared)).collect::<Vec<_>>();
                assert_eq!(plain(&a.0), plain(&b.0), "scene {scene}");
                assert!(a.0.iter().zip(&b.0).all(|(x, y)| (x.ahead - y.ahead).abs() < 1.0));
            }
        }
    }
}
