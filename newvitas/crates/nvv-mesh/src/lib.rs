//! NIF models and LAND terrain as flat meshes: every visible shape of a model in the model's
//! space (the root node's own transform left out, since a reference's transform replaces it),
//! with its diffuse texture path and alpha mode. Conventions from NVForever's
//! docs/spec-notes/nif.md §6 (row-major rotations, p' = R·p, child = parent ∘ child, uniform
//! scale, counter-clockwise front faces) and §3–4 (texture slots, alpha flags, editor markers).

pub mod actor;
pub mod cards;
pub mod swaps;
pub mod terrain;

use fnv_nif::file::NifFile;
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, SceneObject, Transform};
use fnv_nif::schema::Schema;
use fnv_nif::value::{Struct, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    Opaque,
    /// Alpha test, keeping texels with alpha above the threshold (0..255).
    Test(u8),
    Blend,
    /// Additive: the colour times its alpha added to the frame (NiAlphaProperty's blend
    /// with destination factor ONE: glows, a Securitron's screen noise and glass).
    Add,
    /// The frame times its colour (source factor ZERO, destination factor SRC_COLOR
    /// [documented: nif.xml AlphaFlags; NVForever nif.md "Multiply blend"]): the soft shadows
    /// round counters, wall lamps and pillars, 590 shapes, white where they change nothing.
    Multiply,
}

impl Alpha {
    /// Drawn in the transparent pass, after the opaque world (blended or additive).
    pub fn blended(self) -> bool {
        matches!(self, Alpha::Blend | Alpha::Add | Alpha::Multiply)
    }
}

/// One drawable part: a shape's triangles with one texture and one alpha mode.
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// RGBA 0..255; empty when the shape has no vertex colours.
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    /// Archive path of the diffuse texture (`textures\...dds`).
    pub texture: Option<String>,
    pub alpha: Option<Alpha>,
    /// Drawn from both sides ([`two_sided`]).
    pub two_sided: bool,
    /// Shows its texture (times its vertex colours) as it is, no light on it: a
    /// `BSShaderNoLightingProperty` (neon, signs, glows).
    pub unlit: bool,
    /// A reference's emittance source colours its light (shader flag bit 29,
    /// "External_Emittance" [documented: nif.xml]).
    pub external_emittance: bool,
    /// How its alpha follows the angle it is seen at ([`falloff`]).
    pub falloff: Option<[f32; 4]>,
    /// The light it gives off by itself ([`glow`]).
    pub glow: Option<Glow>,
    /// BSSegmentedTriShape segments as triangle ranges (object LOD blocks: one cell each).
    pub segments: Option<Vec<std::ops::Range<usize>>>,
}

/// A lit shape's emissive light: its colour times its multiplier, by the glow map if any.
#[derive(Clone, Debug, PartialEq)]
pub struct Glow {
    pub color: [f32; 3],
    pub map: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub parts: Vec<Part>,
    /// Bounds in model space.
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Model {
    pub fn vertex_count(&self) -> usize {
        self.parts.iter().map(|p| p.positions.len()).sum()
    }
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|p| p.indices.len() / 3).sum()
    }
}

#[derive(Debug)]
pub enum MeshError {
    Parse(String),
}

impl std::fmt::Display for MeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MeshError::Parse(m) => write!(f, "{m}"),
        }
    }
}

/// Texture path as an archive path: lower case, backslashes, everything before `textures\`
/// cut [observed: spec-notes/nif.md §3, resolves 98.1% of authored paths].
pub fn normalize_texture(path: &str) -> Option<String> {
    let p = path.to_ascii_lowercase().replace('/', "\\");
    let p = p.trim();
    if p.is_empty() {
        return None;
    }
    Some(match p.find("textures\\") {
        Some(i) => p[i..].to_string(),
        None => format!("textures\\{}", p.trim_start_matches('\\')),
    })
}

pub(crate) fn compose(parent: &Transform, local: &Transform) -> Transform {
    let (p, l) = (&parent.rotation, &local.rotation);
    let mut r = [0f32; 9];
    for i in 0..3 {
        for j in 0..3 {
            r[i * 3 + j] = (0..3).map(|k| p[i * 3 + k] * l[k * 3 + j]).sum();
        }
    }
    let t = apply(parent, local.translation);
    Transform { translation: t, rotation: r, scale: parent.scale * local.scale }
}

/// p' = T + R·(s·p)
pub fn apply(t: &Transform, v: [f32; 3]) -> [f32; 3] {
    let r = &t.rotation;
    let s = [v[0] * t.scale, v[1] * t.scale, v[2] * t.scale];
    [
        t.translation[0] + r[0] * s[0] + r[1] * s[1] + r[2] * s[2],
        t.translation[1] + r[3] * s[0] + r[4] * s[1] + r[5] * s[2],
        t.translation[2] + r[6] * s[0] + r[7] * s[1] + r[8] * s[2],
    ]
}

pub(crate) fn rotate(t: &Transform, n: [f32; 3]) -> [f32; 3] {
    let r = &t.rotation;
    [r[0] * n[0] + r[1] * n[1] + r[2] * n[2], r[3] * n[0] + r[4] * n[1] + r[5] * n[2], r[6] * n[0] + r[7] * n[1] + r[8] * n[2]]
}

fn text_of(v: &Value) -> Option<&str> {
    match v {
        Value::Str { text: Some(t), .. } => Some(t.as_str()),
        _ => None,
    }
}

/// Whether a shape uses the hair shader: BSShaderFlags bit 18 "Hair" on its lighting
/// property [documented: nif.xml] (hair models, beards, brows).
/// The shape is skin: its shader property's type is 14 "SHADER_SKIN" [documented: nif.xml
/// BSShaderType].
pub(crate) fn skin_shader(dec: &Decoded, shape: &Struct) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.get(p).and_then(|s| s.int("shader_type")) == Some(14))
}

pub(crate) fn hair_shader(dec: &Decoded, shape: &Struct) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.is_a(p as usize, "BSShaderLightingProperty") && dec.get(p).and_then(|s| s.int("shader_flags")).is_some_and(|f| f & (1 << 18) != 0))
}

/// Diffuse texture and alpha mode from a shape's properties.
pub(crate) fn material(dec: &Decoded, shape: &Struct) -> (Option<String>, Option<Alpha>) {
    let (t, a, _) = material_lit(dec, shape);
    (t, a)
}

/// [`material`] and whether the shape is unlit: a `BSShaderNoLightingProperty` shows its
/// texture as it is, with no light on it (a Securitron's face on its screen, signs, glows)
/// [documented: nif.xml BSShaderNoLightingProperty, "Shader property for unlit objects"].
pub(crate) fn material_lit(dec: &Decoded, shape: &Struct) -> (Option<String>, Option<Alpha>, bool) {
    let mut texture = None;
    let mut alpha = None;
    let unlit = shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.is_a(p as usize, "BSShaderNoLightingProperty"));
    for &p in shape.refs("properties").unwrap_or(&[]) {
        let Some(prop) = dec.get(p) else { continue };
        let idx = p as usize;
        if dec.is_a(idx, "NiAlphaProperty") {
            let flags = prop.int("flags").unwrap_or(0);
            let threshold = prop.int("threshold").unwrap_or(0).clamp(0, 255) as u8;
            let blend = flags & 0x1 != 0;
            let test = flags & 0x200 != 0;
            // Blend + test: tested from a threshold of 64, blended below
            // [hypothesis kept by NVForever, spec-notes/nif.md §4].
            // The destination factor in bits 5-8: ONE (0) makes the blend additive, which
            // keeps ignoring its test [documented: nif.xml AlphaFlags; NVForever nif.md
            // "Additive blend"].
            let additive = blend && (flags >> 5) & 0xF == 0;
            let multiply = blend && (flags >> 1) & 0xF == 1 && (flags >> 5) & 0xF == 2;
            alpha = Some(match (blend, test) {
                _ if multiply => Alpha::Multiply,
                _ if additive => Alpha::Add,
                (_, true) if !blend || threshold >= 64 => Alpha::Test(threshold),
                (true, _) => Alpha::Blend,
                _ => Alpha::Opaque,
            });
        } else if dec.is_a(idx, "BSShaderLightingProperty") && texture.is_none() {
            if let Some(set) = prop.block_ref("texture_set").and_then(|s| dec.get(s)) {
                texture = set.list("textures").and_then(|l| l.first()).and_then(text_of).and_then(normalize_texture);
            }
            if texture.is_none() {
                // BSShaderNoLightingProperty names its texture directly.
                texture = prop.text("file_name").and_then(normalize_texture);
            }
        } else if dec.is_a(idx, "TallGrassShaderProperty") && texture.is_none() {
            // Grass names its texture in its shader [NVForever grass.md §2].
            texture = prop.text("file_name").and_then(normalize_texture);
        } else if dec.is_a(idx, "NiTexturingProperty") && texture.is_none() {
            texture = prop
                .strukt("base_texture")
                .and_then(|b| b.block_ref("source"))
                .and_then(|s| dec.get(s))
                .and_then(|src| src.text("file_name"))
                .and_then(normalize_texture);
        }
    }
    (texture, alpha, unlit)
}

/// A shape's NiMaterialProperty: its emissive colour, multiplier and alpha.
fn emissive(dec: &Decoded, shape: &Struct) -> Option<([f32; 3], f32, f32)> {
    let m = shape.refs("properties")?.iter().find(|&&p| dec.is_a(p as usize, "NiMaterialProperty")).and_then(|&p| dec.get(p))?;
    let c = m.floats("emissive_color").filter(|c| c.len() >= 3).map_or([0.0; 3], |c| [c[0], c[1], c[2]]);
    Some((c, m.float("emissive_mult").unwrap_or(1.0), m.float("alpha").unwrap_or(1.0)))
}

/// The emissive light of a shape lit by a BSShaderPPLightingProperty: emissive colour x
/// multiplier x glow map (texture-set slot 2, which on hair and face-gen shapes holds another
/// map: none for those) [NVForever nif.md "Emissive light", nif_spawn.rs `glow_map`].
pub fn glow(dec: &Decoded, shape: &Struct) -> Option<Glow> {
    let (c, mult, _) = emissive(dec, shape)?;
    let color = c.map(|v| v * mult);
    if color.iter().all(|&v| v <= 0.02) {
        return None;
    }
    whole_glow(dec, shape).map(|g| Glow { color, ..g })
}

/// [`glow`] at full white, whatever the stored colour: what a sequence that lights the shape
/// colours.
pub(crate) fn whole_glow(dec: &Decoded, shape: &Struct) -> Option<Glow> {
    let lit = shape.refs("properties")?.iter().find(|&&p| dec.is_a(p as usize, "BSShaderPPLightingProperty")).and_then(|&p| dec.get(p))?;
    if lit.int("shader_flags").unwrap_or(0) & (1 << 10 | 1 << 18) != 0 {
        return None;
    }
    let map = lit.block_ref("texture_set").and_then(|s| dec.get(s)).and_then(|s| s.list("textures")).and_then(|l| l.get(2)).and_then(text_of).and_then(normalize_texture);
    Some(Glow { color: [1.0; 3], map })
}

/// A shape's material as its file has it, and its block (shapes that share one change
/// together).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Material {
    pub block: i32,
    pub emissive: [f32; 3],
    pub mult: f32,
    pub alpha: f32,
}

pub(crate) fn material_of(dec: &Decoded, shape: &Struct) -> Option<Material> {
    let block = shape.refs("properties")?.iter().copied().find(|&p| dec.is_a(p as usize, "NiMaterialProperty"))?;
    let (emissive, mult, alpha) = emissive(dec, shape)?;
    Some(Material { block, emissive, mult, alpha })
}

/// An unlit blended shape the original draws nothing of: its stored material alpha is 0 and
/// its blend scales the colour by its alpha (source factor SRC_ALPHA). The unlit shader's
/// material colour constant takes min(material alpha, 1) as its alpha
/// (`BSShaderNoLighting::SetupGeometryConstants_MaterialColor` @fnv 0x00bc6fe0,
/// fnv_decomp bsshader/bsshadernolighting.cpp), which multiplies the texel's: the dust sheets
/// of `effects\nv\sanddust\sanddust02.nif`, which drew as hard-edged grey quads.
pub fn transparent_unlit(dec: &Decoded, shape: &Struct) -> bool {
    let props = shape.refs("properties").unwrap_or(&[]);
    let blend = props.iter().find(|&&p| dec.is_a(p as usize, "NiAlphaProperty")).and_then(|&p| dec.get(p)?.int("flags")).unwrap_or(0);
    props.iter().any(|&p| dec.is_a(p as usize, "BSShaderNoLightingProperty"))
        && blend & 1 != 0
        && (blend >> 1) & 15 == 6
        && emissive(dec, shape).is_some_and(|e| e.2 <= 0.0)
}

/// The view-angle falloff of a blended `BSShaderNoLightingProperty`: the cosines between which
/// its opacity goes from the third value to the fourth, on a smooth step (light cones, the
/// glows that fill a room). BSShaderFlags bit 6 switches it on
/// (`BSShaderNoLighting::PrepareShaderPass` @fnv 0x00bc9a50; the arithmetic: the game's
/// NOLIGHT006.vso). An empty range or a steady 1 changes nothing.
pub fn falloff(dec: &Decoded, shape: &Struct) -> Option<[f32; 4]> {
    let p = shape.refs("properties")?.iter().find(|&&p| dec.is_a(p as usize, "BSShaderNoLightingProperty")).and_then(|&p| dec.get(p))?;
    if p.int("shader_flags")? & 0x40 == 0 {
        return None;
    }
    let f = [p.float("falloff_start_angle")?, p.float("falloff_stop_angle")?, p.float("falloff_start_opacity")?, p.float("falloff_stop_opacity")?];
    (f.iter().all(|v| v.is_finite()) && f[0] != f[1] && f[2..] != [1.0, 1.0]).then_some(f)
}

/// What an unlit shape's emissive colour makes of its texture: its hue (the colour over its
/// brightest channel), nothing for a black one [NVForever nif.md "Emissive colour of unlit
/// shapes", a hypothesis there, held to the surface colour as it is without a light glow].
pub(crate) fn unlit_tint(dec: &Decoded, shape: &Struct) -> [f32; 3] {
    let c = emissive(dec, shape).map_or([0.0; 3], |e| e.0);
    let most = c.iter().copied().fold(0.0, f32::max);
    if most > 0.0 { c.map(|v| (v / most).clamp(0.0, 1.0)) } else { [1.0; 3] }
}

/// Whether the original draws both sides of a shape: its NiStencilProperty's draw mode is 3,
/// DRAW_BOTH (bits 10-11 of its flags); without one, back faces are culled [documented:
/// nif.xml StencilDrawMode; NVForever fnv-pbr `stencil_double_sided`].
pub fn two_sided(dec: &Decoded, shape: &Struct) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| {
        dec.is_a(p as usize, "NiStencilProperty")
            && dec.get(p).and_then(|s| s.int("draw_mode").or_else(|| s.int("flags").map(|f| f >> 10))).is_some_and(|m| m & 3 == 3)
    })
}

/// Helper geometry the game does not draw: a shape whose properties hold neither a shader
/// property nor a texture (bone display boxes, collision proxies, a Securitron screen's
/// root strip that stuck out of Victor's face) [observed: NVForever nif.md "Helper geometry
/// without a shader", 434 shapes with only a NiMaterialProperty]. Nor is a shape drawn that
/// only bends what lies behind it (shader flag bit 15, "Refraction": the heat under a Mr.
/// Handy, explosion shells), which showed as white chunks: no surface in the original either
/// [NVForever explosion-effects.md section 7, `fnv_pbr::shape::refracts`].
pub(crate) fn helper_shape(dec: &Decoded, shape: &Struct) -> bool {
    let props = shape.refs("properties").unwrap_or(&[]);
    if props.is_empty() {
        return false;
    }
    let shaded = props.iter().any(|&p| dec.is_a(p as usize, "BSShaderProperty"));
    (!shaded && material(dec, shape).0.is_none()) || shader_flag(dec, shape, 15)
}

/// Whether a shape's shader property sets this bit of its BSShaderFlags.
fn shader_flag(dec: &Decoded, shape: &Struct, bit: u32) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.is_a(p as usize, "BSShaderProperty") && dec.get(p).and_then(|s| s.int("shader_flags")).is_some_and(|f| f & 1 << bit != 0))
}

/// Parses a NIF and flattens its visible, unskinned shapes into model space.
pub fn extract(data: &[u8], schema: &Schema) -> Result<Model, MeshError> {
    extract_posed(data, schema, &HashMap::new())
}

/// The names of the nodes in a NIF, lower case, each with its own scale (for posing).
pub fn node_names(data: &[u8], schema: &Schema) -> Result<Vec<String>, MeshError> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    Ok(scene_objects(&file, &dec).iter().filter(|o| o.is_node).filter_map(|o| o.name.as_ref().map(|n| n.to_ascii_lowercase())).collect())
}

/// [`extract`] with the nodes named in `pose` (lower case) put under their parents as it
/// says (translation, row-major rotation; their own scale kept): a jointed object drawn in
/// the pose its reference stores (`XRGD`: the cave's skeletons lying where the original
/// has them, not standing in the file's pose with their arms out).
pub fn extract_posed(data: &[u8], schema: &Schema, pose: &HashMap<String, ([f32; 3], [f32; 9])>) -> Result<Model, MeshError> {
    extract_parts(data, schema, pose, &[], |_, _| {})
}

/// [`extract_posed`] with the textures of the record's swap list ([`swaps`]).
pub fn extract_swapped(data: &[u8], schema: &Schema, pose: &HashMap<String, ([f32; 3], [f32; 9])>, swaps: &[swaps::Swap]) -> Result<Model, MeshError> {
    extract_parts(data, schema, pose, swaps, |_, _| {})
}

/// Where a block is in its model's space; the root counts as identity.
pub(crate) fn world_of(
    b: usize,
    by_block: &HashMap<usize, &SceneObject>,
    world: &mut HashMap<usize, Transform>,
    dec: &Decoded,
    pose: &HashMap<String, ([f32; 3], [f32; 9])>,
) -> Option<Transform> {
    if let Some(t) = world.get(&b) {
        return Some(*t);
    }
    let o = by_block.get(&b)?;
    let local = match o.name.as_ref().and_then(|n| pose.get(&n.to_ascii_lowercase())) {
        Some((t, r)) if o.is_node => Transform { translation: *t, rotation: *r, scale: o.transform.scale },
        _ => o.transform,
    };
    let t = match o.parent {
        None => Transform::IDENTITY, // replaced by the reference's transform
        Some(p) => compose(&world_of(p, by_block, world, dec, pose)?, &local),
    };
    world.insert(b, t);
    Some(t)
}

/// Whether the original does not draw a shape at all: it or a node above it is hidden, or is
/// an editor marker.
pub(crate) fn left_out(dec: &Decoded, o: &SceneObject, by_block: &HashMap<usize, &SceneObject>) -> bool {
    let mut cur = Some(o);
    while let Some(c) = cur {
        let s = dec.get(c.block as i32);
        if s.and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0) {
            return true; // hidden flag
        }
        if c.name.as_deref().is_some_and(|n| n.to_ascii_lowercase().starts_with("editormarker")) {
            return true;
        }
        cur = c.parent.and_then(|p| by_block.get(&p).copied());
    }
    bare(dec, o, by_block)
}

/// Editor geometry copied into a model: a shape with no property at all on itself or a node above
/// it, in a model that has shaded ones. The game draws none (the white sitting figures, capsules
/// and frames in the loungers at the Tops' pool; the user's report, 2026-12-26)
/// [NVForever nif.md section 6 "Shapes with no property at all", `Props::is_helper`].
fn bare(dec: &Decoded, o: &SceneObject, by_block: &HashMap<usize, &SceneObject>) -> bool {
    let mut cur = Some(o);
    while let Some(c) = cur {
        if dec.get(c.block as i32).is_some_and(|s| s.refs("properties").is_some_and(|p| p.iter().any(|&p| p >= 0))) {
            return false;
        }
        cur = c.parent.and_then(|p| by_block.get(&p).copied());
    }
    by_block.keys().any(|&b| dec.get(b as i32).and_then(|s| s.refs("properties")).is_some_and(|p| p.iter().any(|&p| p >= 0 && dec.is_a(p as usize, "BSShaderProperty"))))
}

/// Whether a NIF holds such shapes.
pub fn has_bare(data: &[u8], schema: &Schema) -> bool {
    let Ok(file) = NifFile::parse(data, Some(schema)) else { return false };
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    objects.iter().any(|o| !o.is_node && bare(&dec, o, &by_block))
}

/// [`extract_swapped`] of what stands in a baked cell: without its glow cards ([`cards`]).
pub fn extract_scenery(data: &[u8], schema: &Schema, swaps: &[swaps::Swap]) -> Result<Model, MeshError> {
    extract_all(data, schema, &HashMap::new(), swaps, false, false, |_, _| {})
}

/// Report each emitted shape and its ancestry in exactly the mesh's part order.
pub fn extract_parts(data: &[u8], schema: &Schema, pose: &HashMap<String, ([f32; 3], [f32; 9])>, swaps: &[swaps::Swap],
    visit: impl FnMut(&SceneObject, &HashMap<usize, &SceneObject>)) -> Result<Model, MeshError> {
    extract_all(data, schema, pose, swaps, true, false, visit)
}

/// [`extract_parts`] of a muzzle flash, which is only ever seen from behind the gun: the shapes
/// under a node that turns to the camera are turned to one looking along the model's +Y, the way
/// the shot goes, its up the model's +Z. Kept as the file has them they lay flat, a bright streak
/// to either side of the muzzle (every gun, 2026-12-25).
pub fn extract_flash(data: &[u8], schema: &Schema) -> Result<Model, MeshError> {
    extract_all(data, schema, &HashMap::new(), &[], true, true, |_, _| {})
}

fn extract_all(data: &[u8], schema: &Schema, pose: &HashMap<String, ([f32; 3], [f32; 9])>, swaps: &[swaps::Swap], with_cards: bool, from_behind: bool,
    mut visit: impl FnMut(&SceneObject, &HashMap<usize, &SceneObject>)) -> Result<Model, MeshError> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();

    // World transform of each object inside the model; roots count as identity.
    let mut world: HashMap<usize, Transform> = HashMap::new();
    let swapped = swaps::by_block(swaps, &objects, &|b| dec.is_a(b, "NiGeometry"));
    let mut model = Model { parts: Vec::new(), min: [f32::MAX; 3], max: [f32::MIN; 3] };
    for o in objects.iter().filter(|o| !o.is_node) {
        if left_out(&dec, o, &by_block) {
            continue;
        }
        let Some(shape) = dec.get(o.block as i32) else { continue };
        if shape.block_ref("skin_instance").is_some_and(|s| s >= 0) {
            continue; // skinned: needs the skeleton (actors), not part of static scenery
        }
        let Some(data) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mesh = mesh_data(data);
        if mesh.positions.is_empty() || mesh.triangles.is_empty() {
            continue;
        }
        if helper_shape(&dec, shape) || transparent_unlit(&dec, shape) {
            continue;
        }
        if !with_cards && cards::card(&dec, o, shape, &by_block, |b| world_of(b, &by_block, &mut world, &dec, pose)).is_some() {
            continue;
        }
        let Some(mut t) = world_of(o.block, &by_block, &mut world, &dec, pose) else { continue };
        if from_behind {
            t = cards::seen_from_behind(&dec, o, &by_block, t, |b| world_of(b, &by_block, &mut world, &dec, pose));
        }
        let (mut texture, alpha, unlit) = material_lit(&dec, shape);
        let mut glow = if unlit { None } else { glow(&dec, shape) };
        if !swaps::apply(swapped.get(&o.block), &dec, shape, &mut texture, &mut glow) {
            continue;
        }
        let positions: Vec<[f32; 3]> = mesh.positions.iter().map(|&v| apply(&t, v)).collect();
        for p in &positions {
            for k in 0..3 {
                model.min[k] = model.min[k].min(p[k]);
                model.max[k] = model.max[k].max(p[k]);
            }
        }
        let normals: Vec<[f32; 3]> = mesh.normals.iter().map(|&n| rotate(&t, n)).collect();
        let uvs = mesh.uv_sets.first().cloned().unwrap_or_default();
        let mut colors: Vec<[u8; 4]> = mesh
            .colors
            .iter()
            .map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
            .collect();
        let tint = if unlit { unlit_tint(&dec, shape) } else { [1.0; 3] };
        if tint != [1.0; 3] {
            colors.resize(positions.len(), [255; 4]);
            for c in &mut colors {
                for k in 0..3 {
                    c[k] = (c[k] as f32 * tint[k] + 0.5) as u8;
                }
            }
        }
        let n = positions.len() as u32;
        let indices: Vec<u32> = mesh.triangles.iter().filter(|t| t.iter().all(|&i| i < n)).flatten().copied().collect();
        if indices.is_empty() {
            continue;
        }
        // Segment ranges count triangles of the stored list: only valid when none was dropped.
        let segments = if dec.is_a(o.block, "BSSegmentedTriShape") && indices.len() == mesh.triangles.len() * 3 {
            fnv_nif::scene::segment_triangles(shape, mesh.triangles.len())
        } else {
            None
        };
        visit(o, &by_block);
        let lit_normals = !normals.is_empty();
        model.parts.push(Part { positions, normals, uvs, colors, indices, texture, alpha, two_sided: two_sided(&dec, shape), unlit, external_emittance: shader_flag(&dec, shape, 29), falloff: falloff(&dec, shape).filter(|_| lit_normals && alpha.is_some_and(Alpha::blended)), glow, segments });
    }
    if model.parts.is_empty() {
        model.min = [0.0; 3];
        model.max = [0.0; 3];
    }
    Ok(model)
}

/// Where a model's node is, in the model space [`extract`] flattens shapes into (the root's
/// own transform left out): the first node whose name is one of `names` (without regard to
/// case). Used for a weapon's `##SightingNode` (true iron sights).
pub fn node_transform(data: &[u8], schema: &Schema, names: &[&str]) -> Option<Transform> {
    let file = NifFile::parse(data, Some(schema)).ok()?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let o = objects.iter().find(|o| o.name.as_deref().is_some_and(|n| names.iter().any(|w| n.eq_ignore_ascii_case(w))))?;
    // Up to the root, composing the transforms below it.
    let mut chain: Vec<&SceneObject> = vec![o];
    let mut cur = o.parent;
    while let Some(p) = cur {
        let po = by_block.get(&p)?;
        chain.push(*po);
        cur = po.parent;
    }
    let mut t = Transform::IDENTITY;
    // The last of the chain is the root (identity); compose down from the one below it.
    for c in chain.iter().rev().skip(1) {
        t = compose(&t, &c.transform);
    }
    Some(t)
}

/// One shape of a screen overlay model (a weapon's scope picture, MOD3): every visible
/// shape, the untextured ones too, with its NiAlphaProperty's raw flags (the source and
/// destination factors matter: multiply and additive filters) and its material's emissive
/// colour and alpha [NVForever weapon-scopes.md §3].
#[derive(Clone, Debug, Default)]
pub struct OverlayPart {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub texture: Option<String>,
    /// NiAlphaProperty flags and threshold; none for an opaque shape.
    pub alpha: Option<(u16, u8)>,
    /// NiMaterialProperty emissive colour and alpha (white, 1 without one).
    pub material: [f32; 4],
    /// The vertex colours' alpha counts (shader flag bit 3, "Vertex_Alpha" [documented:
    /// nif.xml]).
    pub vertex_alpha: bool,
}

/// The shapes of an overlay model in the model's space, in the file's order.
pub fn extract_overlay(data: &[u8], schema: &Schema) -> Result<Vec<OverlayPart>, MeshError> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    fn world_of(b: usize, by_block: &HashMap<usize, &SceneObject>) -> Option<Transform> {
        let o = by_block.get(&b)?;
        Some(match o.parent {
            None => Transform::IDENTITY,
            Some(p) => compose(&world_of(p, by_block)?, &o.transform),
        })
    }
    let hidden = |o: &SceneObject| -> bool {
        let mut cur = Some(o);
        while let Some(c) = cur {
            if dec.get(c.block as i32).and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0) {
                return true;
            }
            cur = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        false
    };
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        if hidden(o) {
            continue;
        }
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let Some(md) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mesh = mesh_data(md);
        if mesh.positions.is_empty() || mesh.triangles.is_empty() {
            continue;
        }
        let Some(t) = world_of(o.block, &by_block) else { continue };
        let (texture, _) = material(&dec, shape);
        let mut alpha = None;
        let mut mat = [1.0f32; 4];
        for &p in shape.refs("properties").unwrap_or(&[]) {
            let Some(prop) = dec.get(p) else { continue };
            if dec.is_a(p as usize, "NiAlphaProperty") {
                alpha = Some((prop.int("flags").unwrap_or(0) as u16, prop.int("threshold").unwrap_or(0).clamp(0, 255) as u8));
            } else if dec.is_a(p as usize, "NiMaterialProperty") {
                if let Some(c) = prop.floats("emissive_color").filter(|c| c.len() >= 3) {
                    mat = [c[0], c[1], c[2], mat[3]];
                }
                if let Some(a) = prop.float("alpha") {
                    mat[3] = a;
                }
            }
        }
        let positions: Vec<[f32; 3]> = mesh.positions.iter().map(|&v| apply(&t, v)).collect();
        let n = positions.len() as u32;
        let indices: Vec<u32> = mesh.triangles.iter().filter(|t| t.iter().all(|&i| i < n)).flatten().copied().collect();
        out.push(OverlayPart {
            name: o.name.clone().unwrap_or_default(),
            positions,
            uvs: mesh.uv_sets.first().cloned().unwrap_or_default(),
            colors: mesh.colors.iter().map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect(),
            indices,
            texture,
            alpha,
            material: mat,
            vertex_alpha: shader_flag(&dec, shape, 3),
        });
    }
    Ok(out)
}

/// The `ProjectileNode…` nodes of a creature's body-part model: each one's name and place
/// under the skeleton bone the part's root names (its `Prn` string), the root's own
/// transform kept (NVForever nvf-assets actor.rs `projectile_nodes`: the protectron's
/// `ProjectileNode_RHandLaser` in `1hprhandlaser.nif`, hung from `Bip01 R Forearm`).
pub fn projectile_nodes(data: &[u8], schema: &Schema) -> Option<(String, Vec<(String, [f32; 3])>)> {
    let file = NifFile::parse(data, Some(schema)).ok()?;
    let dec = Decoded::new(&file, data, schema);
    let bone = actor::root_prn(&dec)?;
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut found = Vec::new();
    for o in &objects {
        let Some(name) = o.name.as_deref().filter(|n| n.get(..14).is_some_and(|s| s.eq_ignore_ascii_case("ProjectileNode"))) else { continue };
        let mut chain = vec![o];
        let mut cur = o.parent;
        while let Some(po) = cur.and_then(|p| by_block.get(&p)) {
            chain.push(po);
            cur = po.parent;
        }
        let t = chain.iter().rev().fold(Transform::IDENTITY, |t, c| compose(&t, &c.transform));
        found.push((name.to_string(), [t.translation[0], t.translation[1], t.translation[2]]));
    }
    Some((bone, found))
}
