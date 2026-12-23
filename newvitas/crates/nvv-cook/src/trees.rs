//! Bushes and trees near the player: a few of the original's own twig cards about the crown
//! NVForever's generator grows from the `.spt` (`fnv_spt`, docs/spec-notes/speedtree.md §4-§6).
//! The whole tree has some 2,000 cards; here [`CARDS`] of them, spread over the crown and that
//! much larger, stand in fixed planes [design]. Far away a tree stays its two crossed pictures
//! (`Cooker::tree_model`).

use fnv_spt::Geometry;
use nvv_mesh::{Alpha, Part};

/// Twig cards kept.
pub const CARDS: usize = 18;
/// How large a kept card is against the crown's width.
const CARD: f32 = 0.46;

/// The cards of `g` as a model `size` units over its larger side, in `texture` (the TREE's leaf
/// texture, `cells` its leaf maps' corners [speedtree.md §3 tag 10002]), dimmed towards the ground by
/// `dimming` (CNAM leaf dimming [§6]).
pub fn cards(g: &Geometry, cells: &[[f32; 8]], size: f32, dimming: f32, texture: &str) -> Option<Part> {
    if g.leaves.is_empty() {
        return None;
    }
    let (width, top) = (g.width(), g.top());
    let scale = size / width.max(top).max(1e-6);
    let side = width.min(top * 1.6) * CARD * scale;
    let mut part = Part { texture: Some(texture.to_string()), alpha: Some(Alpha::Test(128)), two_sided: true, ..Default::default() };
    for (n, k) in spread(g, CARDS).into_iter().enumerate() {
        let l = &g.leaves[k];
        let p = l.position.map(|v| v * scale);
        // The card stands in a plane that holds the way up and out from the crown's middle, so
        // twigs point away from it; every other one is turned across, which closes the crown.
        let out = {
            let (x, y) = (l.position[0], l.position[1]);
            let r = (x * x + y * y).sqrt();
            if r > 1e-4 { [x / r, y / r] } else { [1.0, 0.0] }
        };
        let lean = (0.25 + 0.75 * (l.position[2] / top.max(1e-6)).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let up = unit([out[0] * (1.0 - lean), out[1] * (1.0 - lean), 0.35 + lean]);
        let turn = if n % 2 == 0 { 0.5f32 } else { -0.7 };
        let (s, c) = turn.sin_cos();
        let right = unit(cross(up, [out[0] * c - out[1] * s, out[0] * s + out[1] * c, 0.0]));
        let right = if right == [0.0; 3] { [-out[1], out[0], 0.0] } else { right };
        // Its middle a little inside its twig's place, its foot never under the ground.
        let mid: [f32; 3] = std::array::from_fn(|i| p[i] * 0.8);
        let low = mid[2] - side * 0.5 * (up[2].abs() + right[2].abs());
        let lift = (-low).max(0.0) * 0.8;
        let c = cells.get(l.map).copied().unwrap_or([1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
        let base = part.positions.len() as u32;
        // Bottom right, bottom left, top left, top right, as the cell's corners are stored.
        for (j, (a, b)) in [(0.5, -0.5), (-0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)].into_iter().enumerate() {
            let v: [f32; 3] = std::array::from_fn(|i| mid[i] + (right[i] * a + up[i] * b) * side + if i == 2 { lift } else { 0.0 });
            let shade = (g.brightness(dimming, v[2] / scale) * 255.0).clamp(0.0, 255.0) as u8;
            part.positions.push(v);
            part.normals.push(l.normal);
            part.uvs.push([c[2 * j], c[2 * j + 1]]);
            part.colors.push([shade, shade, shade, 255]);
        }
        part.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    Some(part)
}

/// `n` leaves of `g` far from each other: the highest, then always the one farthest from those
/// taken.
fn spread(g: &Geometry, n: usize) -> Vec<usize> {
    let far = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]) * (a[i] - b[i])).sum::<f32>();
    let first = (0..g.leaves.len()).max_by(|&a, &b| g.leaves[a].position[2].total_cmp(&g.leaves[b].position[2])).unwrap_or(0);
    let mut taken = vec![first];
    let mut near: Vec<f32> = g.leaves.iter().map(|l| far(l.position, g.leaves[first].position)).collect();
    while taken.len() < n.min(g.leaves.len()) {
        let k = (0..near.len()).max_by(|&a, &b| near[a].total_cmp(&near[b])).unwrap_or(0);
        taken.push(k);
        for (d, l) in near.iter_mut().zip(&g.leaves) {
            *d = d.min(far(l.position, g.leaves[k].position));
        }
    }
    taken
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if l > 1e-5 { v.map(|x| x / l) } else { [0.0; 3] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_spt::Leaf;

    /// `NVV_SPT=<file.spt> NVV_SPT_OUT=<file>`: the cards of a real tree as text, to look at.
    #[test]
    #[ignore]
    fn a_real_trees_cards() {
        let (Ok(from), Ok(to)) = (std::env::var("NVV_SPT"), std::env::var("NVV_SPT_OUT")) else { return };
        let tree = fnv_spt::Tree::parse(&std::fs::read(from).unwrap()).unwrap();
        let g = fnv_spt::generate(&tree);
        let p = cards(&g, &tree.leaf_uvs, 175.0, 0.05, "t").unwrap();
        let text: String = p.positions.iter().zip(&p.uvs).zip(&p.colors).map(|((v, u), c)| format!("{} {} {} {} {} {}\n", v[0], v[1], v[2], u[0], u[1], c[0])).collect();
        std::fs::write(to, format!("{} {} {}\n{text}", g.leaves.len(), g.width(), g.top())).unwrap();
    }

    /// `NVV_GRASS=<folder of .nif> NVV_NIF=<schema>`: each model's parts, to look at.
    #[test]
    #[ignore]
    fn grass_models() {
        let (Ok(dir), Ok(nif)) = (std::env::var("NVV_GRASS"), std::env::var("NVV_NIF")) else { return };
        let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&nif)).unwrap();
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap().path();
            let m = nvv_mesh::extract(&std::fs::read(&f).unwrap(), &schema);
            if let (Ok(m), Ok(to)) = (&m, std::env::var("NVV_GRASS_OUT")) {
                let text: String = m.parts.iter().map(|p| {
                    let v: String = p.positions.iter().zip(&p.uvs).zip(&p.colors).map(|((v, u), c)| format!("v {} {} {} {} {} {} {}\n", v[0], v[1], v[2], u[0], u[1], c[0], c[3])).collect();
                    v + &p.indices.chunks_exact(3).map(|t| format!("t {} {} {}\n", t[0], t[1], t[2])).collect::<String>()
                }).collect();
                std::fs::write(std::path::Path::new(&to).join(f.with_extension("txt").file_name().unwrap()), text).unwrap();
            }
            println!("{} {:?}", f.file_name().unwrap().to_string_lossy(), m.map(|m| m.parts.iter().map(|p| (p.texture.clone(), p.positions.len(), p.indices.len() / 3, p.alpha, crate::grass::cards(p))).collect::<Vec<_>>()).map_err(|e| e.to_string()));
        }
    }

    #[test]
    fn a_bush_keeps_a_few_cards_over_its_whole_crown() {
        // A dome of 600 twigs, 1.0 wide and 0.6 high.
        let leaves: Vec<Leaf> = (0..600).map(|k| {
            let (a, h) = (k as f32 * 2.4, (k % 20) as f32 / 20.0);
            let r = 0.45 * (1.0 - h * h).sqrt();
            Leaf { position: [a.cos() * r, a.sin() * r, 0.05 + h * 0.5], map: k % 2, size: [0.1; 2], pivot: [0.5; 2], normal: [a.cos() * 0.7, a.sin() * 0.7, 0.7] }
        }).collect();
        let g = Geometry { leaves, crown: [0.05, 0.55], ..Default::default() };
        let cells = [[0.5, 1.0, 0.0, 1.0, 0.0, 0.0, 0.5, 0.0], [1.0, 1.0, 0.5, 1.0, 0.5, 0.0, 1.0, 0.0]];
        let p = cards(&g, &cells, 175.0, 0.05, "t.dds").unwrap();
        assert_eq!((p.positions.len(), p.indices.len()), (CARDS * 4, CARDS * 6));
        let (lo, hi): (Vec<f32>, Vec<f32>) = (0..3).map(|i| (p.positions.iter().map(|v| v[i]).fold(f32::MAX, f32::min), p.positions.iter().map(|v| v[i]).fold(f32::MIN, f32::max))).unzip();
        assert!(hi[0] - lo[0] > 140.0 && hi[0] - lo[0] < 260.0, "{lo:?} {hi:?}");
        assert!(lo[2] > -25.0 && hi[2] > 80.0 && hi[2] < 170.0, "{lo:?} {hi:?}");
        // Darker at the ground.
        let shade = |low: bool| p.positions.iter().zip(&p.colors).filter(|(v, _)| (v[2] < 30.0) == low).map(|(_, c)| c[0] as f32).fold((0.0, 0), |s, c| (s.0 + c, s.1 + 1));
        let (a, b) = (shade(true), shade(false));
        assert!(a.0 / (a.1 as f32) < b.0 / b.1 as f32);
    }
}
