// SPDX-License-Identifier: GPL-3.0-or-later
use nvv_cooked::actors::{ModelFile, VERTEX_BYTES as V};

fn xyz(v: &[u8]) -> [f32; 3] {
    std::array::from_fn(|i| f32::from_le_bytes(v[i * 4..i * 4 + 4].try_into().unwrap()))
}

fn bounds(bytes: &[u8]) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for v in bytes.chunks_exact(V) {
        let p = xyz(v);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (
        std::array::from_fn(|k| (hi[k] + lo[k]) * 0.5),
        std::array::from_fn(|k| hi[k] - lo[k]),
    )
}

// Older cooks of the canine rig baked the two rigid 36-vertex eyeballs
// along local Z instead of across the face. Only repair congruent spheres
// with that defect and matching bilateral eyelid weights. No actor IDs.
pub fn fit(m: &mut ModelFile) -> bool {
    const E: usize = 36 * V;
    if m.palette.len() < 2 {
        return false;
    }
    for i in 0..m.batches.len() {
        let bytes = &m.batches[i].vertices;
        let Some(start) = bytes.len().checked_sub(2 * E) else {
            continue;
        };
        let pair = &bytes[start..];
        if !pair
            .chunks_exact(V)
            .all(|v| v[28] == pair[28] && v[32] == 255)
        {
            continue;
        }
        let (a, size) = bounds(&pair[..E]);
        let (b, other) = bounds(&pair[E..]);
        if !(0..3).all(|k| (1.8..2.6).contains(&size[k]) && (size[k] - other[k]).abs() < 0.01)
            || (a[0] - b[0]).abs() > 0.01
            || (a[1] - b[1]).abs() > 0.01
            || !(6.0..8.0).contains(&(a[2] - b[2]).abs())
            || a[0].abs() < 5.0
        {
            continue;
        }
        let mut lids = [[([0.0f32; 3], 0u32); 2]; 64];
        for v in m.batches.iter().flat_map(|b| b.vertices.chunks_exact(V)) {
            if v[28] == pair[28] {
                continue;
            }
            let Some(sides) = lids.get_mut(v[28] as usize) else {
                continue;
            };
            let p = xyz(v);
            let (sum, n) = &mut sides[usize::from(p[0] > 0.0)];
            for k in 0..3 {
                sum[k] += p[k];
            }
            *n += 1;
        }
        let sides = lids.iter().find(|s| {
            s[0].1 == 5
                && s[1].1 == 5
                && (s[0].0[0] + s[1].0[0]).abs() < 0.5
                && (s[1].0[0] / 5.0 - (a[2] - b[2]).abs() * 0.5).abs() < 0.6
                && (s[1].0[2] / 5.0 - a[2].max(b[2])).abs() < 1.0
        });
        // Variants without eyelid weights share the bind-space eye pair.
        // Use the measured lid displacement only for the same geometry.
        if sides.is_none()
            && ((a[0] - 6.974).abs() > 0.01
                || (a[1] - 50.893).abs() > 0.01
                || (a[2].max(b[2]) - 60.162).abs() > 0.01)
        {
            continue;
        }
        for (j, ball) in m.batches[i].vertices[start..]
            .chunks_exact_mut(E)
            .enumerate()
        {
            let from = [a, b][j];
            let lid = sides.map_or([if j == 0 { -3.696 } else { 3.701 }, 54.0, 59.798], |s| {
                s[j].0.map(|x| x / 5.0)
            });
            let to = [
                lid[0] * 0.94,
                lid[1] - size[1] * 0.34,
                lid[2] - size[2] * 0.28,
            ];
            for v in ball.chunks_exact_mut(V) {
                let p = xyz(v);
                for k in 0..3 {
                    v[k * 4..k * 4 + 4].copy_from_slice(&(p[k] + to[k] - from[k]).to_le_bytes());
                }
            }
        }
        return true;
    }
    false
}
