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
