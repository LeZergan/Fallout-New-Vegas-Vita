// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the landscape's quarters meet with different grounds (`world/seams.bin`, `nvv-cook
//! --seams`): the game's land has a quarter without a ground of its own beside painted ones,
//! and the ground changed along a straight line hundreds of units long. A strip on both sides
//! carries the other's ground over, half at the line and none 512 units off it [design].
//!
//! The file: `NVSM`, u32 cells, then each one's world, x, y, offset and length (u32 or i32),
//! sorted; then the strips of each, as a cooked cell with the same origin as the cell's.

use crate::CookedCell;
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const FILE: &str = "world/seams.bin";
const MAGIC: &[u8; 4] = b"NVSM";
const ENTRY: usize = 20;
/// More cells than any game has: a damaged file asks for no more memory than this.
const MOST: usize = 1 << 17;

type Key = (u32, i32, i32);

struct Seams {
    index: HashMap<Key, (u32, u32)>,
    file: Mutex<crate::files::Cooked>,
}

/// The file of these cells' strips.
pub fn pack(mut cells: Vec<(Key, Vec<u8>)>) -> Vec<u8> {
    cells.sort_by_key(|c| c.0);
    let mut out = MAGIC.to_vec();
    out.extend((cells.len() as u32).to_le_bytes());
    let mut at = 8 + cells.len() * ENTRY;
    for ((w, x, y), b) in &cells {
        out.extend(w.to_le_bytes());
        out.extend(x.to_le_bytes());
        out.extend(y.to_le_bytes());
        out.extend((at as u32).to_le_bytes());
        out.extend((b.len() as u32).to_le_bytes());
        at += b.len();
    }
    cells.into_iter().for_each(|(_, b)| out.extend(b));
    out
}

fn open(dir: &Path) -> io::Result<Seams> {
    let mut file = crate::files::open(dir.join(FILE))?;
    let mut head = [0u8; 8];
    file.read_exact(&mut head)?;
    let n = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
    if &head[..4] != MAGIC || n > MOST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0u8; n * ENTRY];
    file.read_exact(&mut b)?;
    let index = b
        .chunks_exact(ENTRY)
        .map(|e| {
            let v = |k: usize| u32::from_le_bytes(e[k * 4..k * 4 + 4].try_into().unwrap());
            ((v(0), v(1) as i32, v(2) as i32), (v(3), v(4)))
        })
        .collect();
    Ok(Seams { index, file: Mutex::new(file) })
}

fn of(dir: &Path) -> Option<Arc<Seams>> {
    static OPEN: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Seams>>>>> = OnceLock::new();
    let mut all = OPEN.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    all.entry(dir.to_path_buf()).or_insert_with(|| open(dir).ok().map(Arc::new)).clone()
}

/// The strips of one cell, None when it has none (or the cook is older than they are).
fn read(dir: &Path, key: Key) -> Option<CookedCell> {
    let s = of(dir)?;
    let &(at, len) = s.index.get(&key)?;
    let mut b = vec![0u8; (len as usize).min(4 << 20)];
    {
        let mut f = s.file.lock().unwrap_or_else(|p| p.into_inner());
        f.seek(SeekFrom::Start(u64::from(at))).ok()?;
        f.read_exact(&mut b).ok()?;
    }
    CookedCell::from_bytes(&b).ok()
}

/// Lays a cell's strips over its ground, after its own layers.
pub fn add(dir: &Path, cell: &mut CookedCell) {
    if let Some(s) = read(dir, (cell.world, cell.grid.0, cell.grid.1)) {
        join(cell, s);
    }
}

fn join(cell: &mut CookedCell, strips: CookedCell) {
    if strips.origin != cell.origin || cell.pages.len() + strips.pages.len() > u16::MAX as usize {
        return;
    }
    let textures: Vec<u16> = strips
        .textures
        .into_iter()
        .map(|t| cell.textures.iter().position(|o| *o == t).unwrap_or_else(|| {
            cell.textures.push(t);
            cell.textures.len() - 1
        }) as u16)
        .collect();
    let page = cell.pages.len() as u16;
    cell.pages.extend(strips.pages);
    cell.batches.extend(strips.batches.into_iter().filter_map(|b| Some(crate::Batch { texture: *textures.get(b.texture as usize)?, page: b.page + page, ..b })));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AlphaKind, Batch, Page, Span, Tier};

    fn cell(texture: &str, z: f32) -> CookedCell {
        let b = Batch { texture: 0, alpha: AlphaKind::Blend, alpha_ref: 0, tier: Tier::TerrainLayer, cell: 0, two_sided: false, unlit: false, emit: 0, lies: 0, uv_exp: 0, center: [0.0; 3], radius: 1.0, page: 0, lods: [Span { first: 0, count: 3 }; 4] };
        CookedCell { world: 0x3C, grid: (-2, 5), origin: [0.0, 0.0, z], textures: vec![texture.into()], heights: None, pages: vec![Page { vertices: vec![0; crate::VERTEX_BYTES * 3], indices: vec![0, 1, 2] }], batches: vec![b] }
    }

    #[test]
    fn strips_are_read_back_and_join_their_cell_alone() {
        let d = std::env::temp_dir().join(format!("nvv-seams-{}", std::process::id()));
        std::fs::create_dir_all(d.join("world")).unwrap();
        let own = cell("sand.dds", 1.0);
        std::fs::write(d.join(FILE), pack(vec![((0x3C, 7, 7), vec![1, 2]), ((0x3C, -2, 5), cell("road.dds", 1.0).to_packed().unwrap())])).unwrap();
        let mut c = own.clone();
        add(&d, &mut c);
        assert_eq!(c.textures, ["sand.dds", "road.dds"]);
        assert_eq!((c.pages.len(), c.batches.len(), c.batches[1].page, c.batches[1].texture), (2, 2, 1, 1));
        // Damaged, of another place, or laid out about another point: the cell stays as it was.
        for mut other in [CookedCell { grid: (7, 7), ..own.clone() }, CookedCell { grid: (0, 0), ..own.clone() }, CookedCell { origin: [0.0, 0.0, 2.0], ..own.clone() }] {
            let was = other.clone();
            add(&d, &mut other);
            assert_eq!(other, was);
        }
        std::fs::remove_file(d.join(FILE)).unwrap();
        let _ = std::fs::remove_dir(d.join("world"));
        let _ = std::fs::remove_dir(&d);
    }
}
