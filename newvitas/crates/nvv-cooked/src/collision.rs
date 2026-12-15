//! Collision of a cooked cell or interior (`collision/x_y/<world>_<x>_<y>.nvx`,
//! `collision/interiors/<FormID>.nvx`): the solid Havok shapes of its static references as
//! triangles, relative to an origin. The landscape is not in it (its heights are in the cell).

use std::io;

pub const COLLISION_DIR: &str = "collision";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollisionFile {
    pub origin: [f32; 3],
    /// Triangles, relative to `origin`.
    pub triangles: Vec<[[f32; 3]; 3]>,
    /// How many of the last triangles are see-through: solid to bodies, passed by shots
    /// and sight (Havok's TRANSPARENT_SMALL layer: chain-link fences, grating).
    pub see_through: u32,
    /// Each triangle's Havok material code (nif.xml `Fallout3HavokMaterial`, 0 to 127:
    /// stone, wood, metal, glass...), what a shot strikes; empty in files before NVX4
    /// (2026-12-16).
    pub materials: Vec<u8>,
}

/// A cell's collision file.
pub fn cell_path(dir: &std::path::Path, world: u32, grid: (i32, i32)) -> std::path::PathBuf {
    crate::cell_path(dir, COLLISION_DIR, world, grid).with_extension("nvx")
}

/// An interior's collision file.
pub fn interior_path(dir: &std::path::Path, cell: u32) -> std::path::PathBuf {
    dir.join(COLLISION_DIR).join("interiors").join(format!("{cell:08X}.nvx"))
}

impl CollisionFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let with_materials = self.materials.len() == self.triangles.len() && !self.triangles.is_empty();
        let mut w = if with_materials { b"NVX4".to_vec() } else { b"NVX3".to_vec() };
        for v in self.origin {
            w.extend_from_slice(&v.to_le_bytes());
        }
        w.extend_from_slice(&(self.triangles.len() as u32).to_le_bytes());
        w.extend_from_slice(&self.see_through.min(self.triangles.len() as u32).to_le_bytes());
        // Each corner once, in the order met, and the triangles as how far back from the
        // newest corner each of theirs lies (0: a new one).
        let mut seen: std::collections::HashMap<[u32; 3], u32> = std::collections::HashMap::new();
        let (mut corners, mut back) = (Vec::new(), Vec::with_capacity(self.triangles.len() * 12));
        for p in self.triangles.iter().flatten() {
            let new = seen.len() as u32;
            let i = *seen.entry(p.map(f32::to_bits)).or_insert_with(|| {
                p.iter().for_each(|v| corners.extend_from_slice(&v.to_le_bytes()));
                new
            });
            back.extend_from_slice(&(seen.len() as u32 - 1 - i + u32::from(i != new)).to_le_bytes());
        }
        w.extend_from_slice(&(seen.len() as u32).to_le_bytes());
        let runs = [(w.len(), 0), (corners.len(), 12)];
        w.extend_from_slice(&corners);
        // The distances' four bytes apart: the high ones are almost all zero.
        for k in 0..4 {
            w.extend(back.iter().skip(k).step_by(4));
        }
        if with_materials {
            w.extend_from_slice(&self.materials);
        }
        crate::codec::pack_runs(&w, &runs)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<CollisionFile> {
        let raw = crate::unpack(bytes)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "collision file");
        if raw.len() >= 28 && (&raw[..4] == b"NVX3" || &raw[..4] == b"NVX4") {
            return CollisionFile::indexed(&raw, &raw[..4] == b"NVX4").ok_or_else(bad);
        }
        // NVX1 (before 2026-12-02) has no see-through count; both hold each corner in full.
        let v2 = raw.len() >= 24 && &raw[..4] == b"NVX2";
        if !v2 && (raw.len() < 20 || &raw[..4] != b"NVX1") {
            return Err(bad());
        }
        let f = |o: usize| f32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let u = |o: usize| u32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let origin = [f(4), f(8), f(12)];
        let n = u(16) as usize;
        let (see_through, start) = if v2 { (u(20), 24) } else { (0, 20) };
        if raw.len() < start + n * 36 || see_through as usize > n {
            return Err(bad());
        }
        let triangles = (0..n)
            .map(|i| {
                let o = start + i * 36;
                [[f(o), f(o + 4), f(o + 8)], [f(o + 12), f(o + 16), f(o + 20)], [f(o + 24), f(o + 28), f(o + 32)]]
            })
            .collect();
        Ok(CollisionFile { origin, triangles, see_through, materials: Vec::new() })
    }

    fn indexed(raw: &[u8], with_materials: bool) -> Option<CollisionFile> {
        let u = |o: usize| u32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let f = |o: usize| f32::from_bits(u(o));
        let (n, see_through, corners) = (u(16) as usize, u(20), u(24) as usize);
        let (points, back) = raw[28..].split_at_checked(corners.checked_mul(12)?)?;
        let m = n.checked_mul(3)?;
        let (back, materials) = back.split_at_checked(m.checked_mul(4)?)?;
        if see_through as usize > n || materials.len() != if with_materials { n } else { 0 } {
            return None;
        }
        let point = |i: usize| -> [f32; 3] { std::array::from_fn(|k| f32::from_le_bytes(points[i * 12 + k * 4..i * 12 + k * 4 + 4].try_into().unwrap())) };
        let mut met = 0usize;
        let mut triangles = Vec::with_capacity(n);
        for t in 0..n {
            let mut tri = [[0.0; 3]; 3];
            for (k, p) in tri.iter_mut().enumerate() {
                let i = t * 3 + k;
                let d = u32::from_le_bytes([back[i], back[m + i], back[2 * m + i], back[3 * m + i]]) as usize;
                met += usize::from(d == 0);
                // One back from the next new corner's place is the newest.
                let at = if d == 0 { met.checked_sub(1)? } else { met.checked_sub(d)? };
                if at >= corners {
                    return None;
                }
                *p = point(at);
            }
            triangles.push(tri);
        }
        Some(CollisionFile { origin: [f(4), f(8), f(12)], triangles, see_through, materials: materials.to_vec() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let t = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let c = CollisionFile { origin: [1.0, 2.0, 3.0], triangles: vec![t, t], see_through: 1, materials: Vec::new() };
        assert_eq!(CollisionFile::from_bytes(&c.to_packed()).unwrap(), c);
        // With a material each (NVX4): wood and metal.
        let c = CollisionFile { materials: vec![9, 5], ..c };
        assert_eq!(CollisionFile::from_bytes(&c.to_packed()).unwrap(), c);
    }
}
