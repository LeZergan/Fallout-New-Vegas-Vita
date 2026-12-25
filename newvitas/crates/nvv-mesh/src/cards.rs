//! Glow cards: the flat shapes under a node that turns to the camera (`NiBillboardNode`:
//! the glows of hanging lamps, sconces, torches and alarm lights). A baked cell keeps the
//! file's pose, so they are left out of it ([`crate::extract_scenery`]) and drawn as sprites
//! at their place (`nvv_cooked::blastfx::PLACED_FILE`).
//!
//! The node's +z goes to the camera and its +y up (`NiBillboardNode::OnVisible` @fnv
//! 0x00a7e610; NVForever docs/spec-notes/billboard-nodes.md). The modes that turn about one
//! axis only (1, 5, 9: flames, beams) stay in the bake.

use crate::{apply, material_lit, shader_flag, unlit_tint, MeshError};
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, SceneObject, Transform};
use fnv_nif::schema::Schema;
use fnv_nif::value::Struct;
use fnv_nif::NifFile;
use std::collections::HashMap;

/// A flat shape that always faces the camera, in its model's space.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub at: [f32; 3],
    /// Width and height.
    pub size: [f32; 2],
    /// Its texture's rectangle: left, top, right, bottom.
    pub uv: [f32; 4],
    pub texture: String,
    /// NiAlphaProperty's source and destination factors, in NIF enum order.
    pub blend: [u8; 2],
    pub color: [f32; 4],
    /// Takes the light of where it is.
    pub lit: bool,
}

/// The node above a shape that turns all of it to the camera, the nearest one.
fn turner<'a>(dec: &Decoded, o: &SceneObject, by_block: &HashMap<usize, &'a SceneObject>) -> Option<&'a SceneObject> {
    let mut at = o.parent;
    while let Some(n) = at.and_then(|p| by_block.get(&p).copied()) {
        // The root turns nothing here: a placed model's root is the reference itself.
        if n.parent.is_some() && dec.is_a(n.block, "NiBillboardNode") {
            let mode = dec.get(n.block as i32).and_then(|s| s.int("billboard_mode")).unwrap_or(0);
            return (!matches!(mode, 1 | 5 | 9)).then_some(n);
        }
        at = n.parent;
    }
    None
}

/// Where `t`, the place of a shape in its model, is once the node above it that turns to the camera
/// has turned to one behind the model, looking along +Y ([`crate::extract_flash`]). The node's +z
/// goes to the camera and its +y up; of the modes that turn about one axis (1, 5, 9) the +y stays,
/// and the +z goes as near to the camera as that lets it: up, from above the barrel.
pub(crate) fn seen_from_behind(dec: &Decoded, o: &SceneObject, by_block: &HashMap<usize, &SceneObject>, t: Transform, mut world: impl FnMut(usize) -> Option<Transform>) -> Transform {
    let mut at = o.parent;
    while let Some(n) = at.and_then(|p| by_block.get(&p).copied()) {
        if n.parent.is_some() && dec.is_a(n.block, "NiBillboardNode") {
            let Some(w) = world(n.block) else { return t };
            let mode = dec.get(n.block as i32).and_then(|s| s.int("billboard_mode")).unwrap_or(0);
            return turned(&t, &w, matches!(mode, 1 | 5 | 9));
        }
        at = n.parent;
    }
    t
}

/// `t` under a node standing at `w`, the node turned as [`seen_from_behind`] has it.
fn turned(t: &Transform, w: &Transform, about_up: bool) -> Transform {
    let r = &w.rotation;
    // The turned node's axes in the model (row-major, its x, y and z the columns).
    let to = if about_up {
        let y = [r[1], r[4], r[7]];
        let up = [0.0, -0.5, 1.0];
        let along: f32 = (0..3).map(|k| up[k] * y[k]).sum();
        let z: [f32; 3] = std::array::from_fn(|k| up[k] - along * y[k]);
        let long = z.iter().map(|v| v * v).sum::<f32>().sqrt();
        if long < 1e-3 {
            return t.clone();
        }
        let z = z.map(|v| v / long);
        let x = [y[1] * z[2] - y[2] * z[1], y[2] * z[0] - y[0] * z[2], y[0] * z[1] - y[1] * z[0]];
        [x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]]
    } else {
        [1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0]
    };
    // The change of the node's turn: `to` after its own undone.
    let by: [f32; 9] = std::array::from_fn(|i| (0..3).map(|k| to[i / 3 * 3 + k] * r[i % 3 * 3 + k]).sum());
    let turn = |v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| (0..3).map(|k| by[i * 3 + k] * v[k]).sum()) };
    let off = turn(std::array::from_fn(|k| t.translation[k] - w.translation[k]));
    Transform {
        rotation: std::array::from_fn(|i| (0..3).map(|k| by[i / 3 * 3 + k] * t.rotation[k * 3 + i % 3]).sum()),
        translation: std::array::from_fn(|k| w.translation[k] + off[k]),
        ..t.clone()
    }
}

/// The card a shape is; `world`: its place in the model, `None` when it is no flat blended
/// shape under such a node.
pub(crate) fn card(dec: &Decoded, o: &SceneObject, shape: &Struct, by_block: &HashMap<usize, &SceneObject>, mut world: impl FnMut(usize) -> Option<Transform>) -> Option<Card> {
    let node = turner(dec, o, by_block)?;
    let (texture, alpha, unlit) = material_lit(dec, shape);
    if !alpha?.blended() {
        return None;
    }
    let mesh = mesh_data(shape.block_ref("data").and_then(|d| dec.get(d))?);
    let uvs = mesh.uv_sets.first()?;
    if mesh.positions.len() < 3 || uvs.len() != mesh.positions.len() {
        return None;
    }
    // In the turning node's space: its place among the nodes, undone.
    let (m, n) = (world(o.block)?, world(node.block)?);
    let r = &n.rotation;
    let local: Vec<[f32; 3]> = mesh.positions.iter().map(|&p| {
        let w = apply(&m, p);
        let d: [f32; 3] = std::array::from_fn(|k| (w[k] - n.translation[k]) / n.scale);
        std::array::from_fn(|k| r[k] * d[0] + r[3 + k] * d[1] + r[6 + k] * d[2])
    }).collect();
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &local {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    if size[0] <= 0.0 || size[1] <= 0.0 || hi[2] - lo[2] > 0.1 * size[0].min(size[1]) {
        return None;
    }
    // The texture at the corner nearest the top left and the bottom right.
    let corner = |x: f32, y: f32| {
        let far = |p: &[f32; 3]| (p[0] - x).powi(2) + (p[1] - y).powi(2);
        (0..local.len()).min_by(|&a, &b| far(&local[a]).total_cmp(&far(&local[b]))).map(|i| uvs[i])
    };
    let (a, b) = (corner(lo[0], hi[1])?, corner(hi[0], lo[1])?);
    // A plain picture: its texture lies straight across it. Wisps of smoke, whose cloth-like
    // sheets a sprite cannot show, stay as they were.
    let off = |i: usize| {
        let (x, y) = ((local[i][0] - lo[0]) / size[0], (hi[1] - local[i][1]) / size[1]);
        (uvs[i][0] - a[0] - (b[0] - a[0]) * x).abs().max((uvs[i][1] - a[1] - (b[1] - a[1]) * y).abs())
    };
    if (0..local.len()).any(|i| off(i) > 0.05) {
        return None;
    }
    let flags = shape.refs("properties")?.iter().find(|&&p| dec.is_a(p as usize, "NiAlphaProperty")).and_then(|&p| dec.get(p)?.int("flags"))?;
    let tint = if unlit { unlit_tint(dec, shape) } else { [1.0; 3] };
    let material = shape.refs("properties")?.iter().find(|&&p| dec.is_a(p as usize, "NiMaterialProperty")).and_then(|&p| dec.get(p)?.float("alpha")).unwrap_or(1.0);
    let count = mesh.colors.len().max(1) as f32;
    let mean: [f32; 4] = if mesh.colors.is_empty() { [1.0; 4] } else { std::array::from_fn(|k| mesh.colors.iter().map(|c| c[k].clamp(0.0, 1.0)).sum::<f32>() / count) };
    let mid = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
    Some(Card {
        at: apply(&n, mid),
        size: size.map(|s| s * n.scale),
        uv: [a[0], a[1], b[0], b[1]],
        texture: texture?,
        blend: [((flags >> 1) & 15) as u8, ((flags >> 5) & 15) as u8],
        color: [mean[0] * tint[0], mean[1] * tint[1], mean[2] * tint[2], mean[3] * material.clamp(0.0, 1.0)],
        lit: !unlit && !shader_flag(dec, shape, 29),
    })
}

/// The cards of a model.
pub fn cards(data: &[u8], schema: &Schema) -> Result<Vec<Card>, MeshError> {
    if !data.windows(15).any(|w| w == b"NiBillboardNode") {
        return Ok(Vec::new());
    }
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut world = HashMap::new();
    Ok(objects
        .iter()
        .filter(|o| !o.is_node && !crate::left_out(&dec, o, &by_block))
        .filter_map(|o| card(&dec, o, dec.get(o.block as i32)?, &by_block, |b| crate::world_of(b, &by_block, &mut world, &dec, &HashMap::new())))
        .filter(|c| c.color[3] > 0.0)
        .collect())
}

#[cfg(test)]
mod flash_tests {
    use super::*;

    #[test]
    fn a_flash_faces_who_fires_and_its_flames_stay_along_the_barrel() {
        let at = |rotation| Transform { rotation, translation: [0.25, 8.5, -0.3], scale: 1.0 };
        let flat = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        // The round glow, lying flat in the file, stands across the barrel about the same middle.
        let w = at(flat);
        let t = turned(&w, &w, false);
        let p = apply(&t, [10.0, 5.0, 0.0]);
        assert!((p[0] - 10.25).abs() < 1e-4 && (p[1] - 8.5).abs() < 1e-4 && (p[2] - 4.7).abs() < 1e-4, "{p:?}");
        // The flames, on edge in the file, keep their length along +Y and lie open to the eye above.
        let w = at([0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0]);
        let t = turned(&w, &w, true);
        let along = apply(&t, [0.0, 20.0, 0.0]);
        assert!((along[1] - 28.5).abs() < 1e-3 && (along[0] - 0.25).abs() < 1e-3);
        let side = apply(&t, [6.0, 0.0, 0.0]);
        assert!((side[0] - 0.25).abs() > 5.9 && (side[2] + 0.3).abs() < 1e-3, "{side:?}");
    }
}
