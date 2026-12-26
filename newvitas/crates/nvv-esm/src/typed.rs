//! Typed decoding of the records the first scene needs: placed references, landscape, cell
//! lighting/water and base objects' model paths. Plain structs, no JSON values.
//!
//! Layouts and conventions follow NVForever's clean-room notes (docs/spec-notes/world.md §2–4)
//! and its schema (schemas/fnv/world.json), both tagged [documented]/[observed] there.

use crate::RecordData;

/// Header flag bits of references [documented: spec-notes/world.md].
pub mod ref_flags {
    pub const DELETED: u32 = 0x20;
    pub const PERSISTENT: u32 = 0x400;
    pub const INITIALLY_DISABLED: u32 = 0x800;
    pub const VISIBLE_WHEN_DISTANT: u32 = 0x8000;
}

/// Record types that place something in a cell with NAME + DATA (position, rotation).
pub const PLACEMENT_SIGS: [&[u8; 4]; 9] = [b"REFR", b"ACHR", b"ACRE", b"PGRE", b"PMIS", b"PBEA", b"PFLA", b"PCBE", b"PBAR"];

pub fn is_placement(sig: &[u8; 4]) -> bool {
    PLACEMENT_SIGS.iter().any(|s| *s == sig)
}

fn f32_at(d: &[u8], i: usize) -> f32 {
    f32::from_le_bytes(d[i..i + 4].try_into().unwrap())
}
fn u32_at(d: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(d[i..i + 4].try_into().unwrap())
}
fn i32_at(d: &[u8], i: usize) -> i32 {
    i32::from_le_bytes(d[i..i + 4].try_into().unwrap())
}

/// A placed reference. 48 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub form_id: u32,
    pub sig: [u8; 4],
    /// Base object (load-order FormID).
    pub base: u32,
    pub pos: [f32; 3],
    /// Stored angles in radians (x, y, z).
    pub rot: [f32; 3],
    pub scale: f32,
    /// Enable parent reference (0 = none) and whether this reference shows when it is off.
    pub enable_parent: u32,
    pub enable_opposite: bool,
    /// Record header flags (see [`ref_flags`]).
    pub flags: u32,
    /// Has a primitive (XPRM): a room, portal or occlusion marker, a trigger or a collision
    /// box. Never drawn as its base's model [observed/hypothesis: NVForever
    /// level-design.md §4.1].
    pub primitive: bool,
    /// XRDS: on a light reference, an offset added to its light's radius (0 when absent;
    /// `Light::placed_radius`).
    pub radius: f32,
    /// XEMI: the light or region its glow takes its colour from (0 = none).
    pub emittance: u32,
    /// XSRF bit 1: stands in for something seen from far off, and is shown by the player's region
    /// instead of its cell (`nvv_cooked::imposters`) [documented: xEdit REFR].
    pub imposter: bool,
}

impl Placement {
    pub fn deleted(&self) -> bool {
        self.flags & ref_flags::DELETED != 0
    }
    pub fn initially_disabled(&self) -> bool {
        self.flags & ref_flags::INITIALLY_DISABLED != 0
    }

    /// World rotation `Rx(−x) · Ry(−y) · Rz(−z)` (rotates column vectors), row-major
    /// [observed: spec-notes/world.md §4].
    pub fn rotation(&self) -> [[f32; 3]; 3] {
        let (sx, cx) = (-self.rot[0]).sin_cos();
        let (sy, cy) = (-self.rot[1]).sin_cos();
        let (sz, cz) = (-self.rot[2]).sin_cos();
        let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
        let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
        let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
        mul3(&mul3(&rx, &ry), &rz)
    }
}

fn mul3(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

/// `XRGD` "Ragdoll Bones" of the references decoded so far, by FormID (few carry it: a
/// placement stays small and plain; posed clutter asks here).
static RAGDOLLS: std::sync::Mutex<Option<std::collections::HashMap<u32, Vec<u8>>>> = std::sync::Mutex::new(None);

/// The `XRGD` bytes of reference `form_id`, once [`placement`] has decoded it.
pub fn ragdoll_bones(form_id: u32) -> Option<Vec<u8>> {
    RAGDOLLS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&form_id).cloned()
}

/// Decodes a placed reference. `remap` turns the record's plugin-local FormIDs into
/// load-order FormIDs (the header's FormID is already remapped by the store).
pub fn placement(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<Placement> {
    if !is_placement(&r.header.sig) {
        return None;
    }
    let mut p = Placement {
        form_id: r.header.form_id,
        sig: r.header.sig,
        base: 0,
        pos: [0.0; 3],
        rot: [0.0; 3],
        scale: 1.0,
        enable_parent: 0,
        enable_opposite: false,
        flags: r.header.flags,
        primitive: false,
        radius: 0.0,
        emittance: 0,
        imposter: false,
    };
    let (mut saw_name, mut saw_data, mut saw_scale, mut saw_esp) = (false, false, false, false);
    r.visit(|sig, d| match sig {
        b"NAME" if !saw_name && d.len() >= 4 => {
            p.base = remap(u32_at(d, 0));
            saw_name = true;
        }
        b"DATA" if !saw_data && d.len() >= 24 => {
            p.pos = [f32_at(d, 0), f32_at(d, 4), f32_at(d, 8)];
            p.rot = [f32_at(d, 12), f32_at(d, 16), f32_at(d, 20)];
            saw_data = true;
        }
        b"XSCL" if !saw_scale && d.len() >= 4 => {
            p.scale = f32_at(d, 0);
            saw_scale = true;
        }
        b"XPRM" => p.primitive = true,
        // The pose a designer left a jointed object in, kept aside (`ragdoll_bones`).
        b"XRGD" if !d.is_empty() => {
            RAGDOLLS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(std::collections::HashMap::new).insert(r.header.form_id, d.to_vec());
        }
        b"XRDS" if d.len() >= 4 => p.radius = f32_at(d, 0),
        b"XEMI" if d.len() >= 4 => p.emittance = remap(u32_at(d, 0)),
        b"XSRF" if d.len() >= 4 => p.imposter = u32_at(d, 0) & 2 != 0,
        b"XESP" if !saw_esp && d.len() >= 5 => {
            p.enable_parent = remap(u32_at(d, 0));
            p.enable_opposite = d[4] & 1 != 0;
            saw_esp = true;
        }
        _ => {}
    })
    .ok()?;
    // A deleted override can carry no NAME/DATA; it still matters (it hides the reference).
    if !saw_name && !p.deleted() {
        return None;
    }
    Some(p)
}

/// Vertices per side of a landscape cell.
pub const LAND_SIDE: usize = 33;
pub const LAND_VERTS: usize = LAND_SIDE * LAND_SIDE;

#[derive(Clone, Debug)]
pub struct LandLayer {
    /// 0 bottom-left, 1 bottom-right, 2 top-left, 3 top-right.
    pub quadrant: u8,
    pub layer: i16,
    /// LTEX FormID (load order).
    pub texture: u32,
    /// (vertex position in the 17x17 quadrant grid, opacity).
    pub alpha: Vec<(u16, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct Land {
    pub flags: u32,
    /// World-unit heights, rows south → north, columns west → east (33 × 33).
    pub heights: Option<Box<[f32]>>,
    /// Signed normals, same layout [observed: spec-notes/world.md].
    pub normals: Option<Box<[[i8; 3]]>>,
    pub colors: Option<Box<[[u8; 3]]>>,
    /// Base LTEX per quadrant (0 = the default landscape texture).
    pub base: [u32; 4],
    pub layers: Vec<LandLayer>,
}

impl Land {
    pub fn height(&self, x: usize, y: usize) -> Option<f32> {
        self.heights.as_ref().map(|h| h[y * LAND_SIDE + x])
    }

    pub fn heap_bytes(&self) -> usize {
        self.heights.as_ref().map_or(0, |h| h.len() * 4)
            + self.normals.as_ref().map_or(0, |n| n.len() * 3)
            + self.colors.as_ref().map_or(0, |c| c.len() * 3)
            + self.layers.iter().map(|l| std::mem::size_of::<LandLayer>() + l.alpha.capacity() * 8).sum::<usize>()
    }
}

/// VHGT: offset, then 33 × 33 i8 steps. The first value of each row steps from the first
/// value of the previous row; every other value steps from its western neighbour; × 8
/// [documented; layout observed: spec-notes/world.md].
pub fn decode_heights(d: &[u8]) -> Option<Box<[f32]>> {
    if d.len() < 4 + LAND_VERTS {
        return None;
    }
    let mut out = vec![0f32; LAND_VERTS].into_boxed_slice();
    let mut row_start = f32_at(d, 0);
    for y in 0..LAND_SIDE {
        row_start += f32::from(d[4 + y * LAND_SIDE] as i8);
        let mut h = row_start;
        out[y * LAND_SIDE] = h * 8.0;
        for x in 1..LAND_SIDE {
            h += f32::from(d[4 + y * LAND_SIDE + x] as i8);
            out[y * LAND_SIDE + x] = h * 8.0;
        }
    }
    Some(out)
}

pub fn land(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<Land> {
    if &r.header.sig != b"LAND" {
        return None;
    }
    let mut land = Land::default();
    let mut current: Option<LandLayer> = None;
    r.visit(|sig, d| match sig {
        b"DATA" if d.len() >= 4 => land.flags = u32_at(d, 0),
        b"VHGT" if land.heights.is_none() => land.heights = decode_heights(d),
        b"VNML" if land.normals.is_none() && d.len() >= LAND_VERTS * 3 => {
            land.normals = Some(d.chunks_exact(3).take(LAND_VERTS).map(|c| [c[0] as i8, c[1] as i8, c[2] as i8]).collect());
        }
        b"VCLR" if land.colors.is_none() && d.len() >= LAND_VERTS * 3 => {
            land.colors = Some(d.chunks_exact(3).take(LAND_VERTS).map(|c| [c[0], c[1], c[2]]).collect());
        }
        b"BTXT" if d.len() >= 8 => {
            let q = (d[4] & 3) as usize;
            land.base[q] = remap(u32_at(d, 0));
        }
        b"ATXT" if d.len() >= 8 => {
            if let Some(l) = current.take() {
                land.layers.push(l);
            }
            current = Some(LandLayer {
                quadrant: d[4] & 3,
                layer: i16::from_le_bytes([d[6], d[7]]),
                texture: remap(u32_at(d, 0)),
                alpha: Vec::new(),
            });
        }
        b"VTXT" => {
            if let Some(l) = current.as_mut() {
                l.alpha.extend(d.chunks_exact(8).map(|c| (u16::from_le_bytes([c[0], c[1]]), f32_at(c, 4))));
            }
        }
        _ => {}
    })
    .ok()?;
    if let Some(l) = current.take() {
        land.layers.push(l);
    }
    Some(land)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellLighting {
    pub ambient: [u8; 3],
    pub directional: [u8; 3],
    pub fog: [u8; 3],
    pub fog_near: f32,
    pub fog_far: f32,
    /// The fog curve's power; 1 (linear) where the record has none.
    pub fog_power: f32,
    pub directional_rotation_xy: i32,
    pub directional_rotation_z: i32,
}

impl CellLighting {
    /// An XCLL or a lighting template's DATA (the same layout).
    fn parse(d: &[u8]) -> Option<CellLighting> {
        (d.len() >= 28).then(|| CellLighting {
            ambient: [d[0], d[1], d[2]],
            directional: [d[4], d[5], d[6]],
            fog: [d[8], d[9], d[10]],
            fog_near: f32_at(d, 12),
            fog_far: f32_at(d, 16),
            fog_power: if d.len() >= 40 { f32_at(d, 36) } else { 1.0 },
            directional_rotation_xy: i32_at(d, 20),
            directional_rotation_z: i32_at(d, 24),
        })
    }

    /// The cell's light with what it takes from its lighting `template` (LTMP), field by field
    /// as its inherit flags (LNAM) say: TESObjectCELL::GetDataAmbient @fnv 0x00544750 (1),
    /// directional 0x00544830 (2), GetDataDirectionalXY 0x00544910 and Z 0x00544970 (0x20),
    /// GetDataFog 0x005449d0 (4), near 0x00544ab0 (8) (fallout_shared/tesobjectcell.cpp); the
    /// fog's far end and power by the flags xEdit names (0x10, 0x100).
    pub fn under(self, t: &CellLighting, flags: u32) -> CellLighting {
        let of = |bit: u32| flags & bit != 0;
        CellLighting {
            ambient: if of(1) { t.ambient } else { self.ambient },
            directional: if of(2) { t.directional } else { self.directional },
            fog: if of(4) { t.fog } else { self.fog },
            fog_near: if of(8) { t.fog_near } else { self.fog_near },
            fog_far: if of(0x10) { t.fog_far } else { self.fog_far },
            fog_power: if of(0x100) { t.fog_power } else { self.fog_power },
            directional_rotation_xy: if of(0x20) { t.directional_rotation_xy } else { self.directional_rotation_xy },
            directional_rotation_z: if of(0x20) { t.directional_rotation_z } else { self.directional_rotation_z },
        }
    }
}

/// A lighting template's light (LGTM DATA).
pub fn light_template(r: &RecordData) -> Option<CellLighting> {
    (&r.header.sig == b"LGTM").then(|| r.find(b"DATA")).flatten().and_then(|d| CellLighting::parse(&d))
}

/// The lighting template a cell names (LTMP, in the load order) and its inherit flags (LNAM).
pub fn cell_template(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<(u32, u32)> {
    let word = |sig: &[u8; 4]| r.find(sig).filter(|d| d.len() >= 4).map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
    word(b"LTMP").filter(|&t| t != 0).map(|t| (remap(t), word(b"LNAM").unwrap_or(0)))
}

#[derive(Clone, Debug, Default)]
pub struct CellInfo {
    pub edid: Option<String>,
    pub flags: u8,
    pub water_height: Option<f32>,
    pub lighting: Option<CellLighting>,
    /// Exterior: the landscape quadrants that are not drawn, one bit each.
    pub hidden_land: u32,
}

/// CELL DATA, XCLC, XCLW and XCLL [documented: schemas/fnv/world.json]. The light is the
/// cell's own, without its template's ([`CellLighting::under`]).
pub fn cell_info(r: &RecordData) -> CellInfo {
    let mut c = CellInfo { edid: r.edid(), ..Default::default() };
    let _ = r.visit(|sig, d| match sig {
        b"DATA" if !d.is_empty() => c.flags = d[0],
        b"XCLC" if d.len() >= 12 => c.hidden_land = u32::from_le_bytes([d[8], d[9], d[10], d[11]]) & 15,
        b"XCLW" if d.len() >= 4 => c.water_height = Some(f32_at(d, 0)),
        b"XCLL" if d.len() >= 28 => c.lighting = CellLighting::parse(d),
        _ => {}
    });
    c
}

/// The world model of a base object, as an archive path (lower case, backslashes): NIFs under
/// `meshes\`, SpeedTree `.spt` files under `trees\` [observed: spec-notes/speedtree.md].
/// Armour's world model is MOD2; everything else uses MODL.
pub fn model_path(r: &RecordData) -> Option<String> {
    let prefer = if &r.header.sig == b"ARMO" { b"MOD2" } else { b"MODL" };
    let raw = r.find(prefer).or_else(|| r.find(b"MODL"))?;
    archive_path(&raw)
}

/// The texture swaps of the model [`model_path`] gives (MODS beside MODL, MO2S beside an
/// armour's MOD2), as (3D index, TXST in the load order) [documented: xEdit wbMODS: a count,
/// then for each the 3D name, the texture set and the 3D index].
pub fn texture_swaps(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Vec<(i32, u32)> {
    let sub = if &r.header.sig == b"ARMO" && r.find(b"MOD2").is_some() { b"MO2S" } else { b"MODS" };
    r.find(sub).map(|d| read_swaps(&d, remap)).unwrap_or_default()
}

fn read_swaps(d: &[u8], remap: &dyn Fn(u32) -> u32) -> Vec<(i32, u32)> {
    let word = |at: usize| d.get(at..at.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut out = Vec::new();
    let mut at = 4;
    for _ in 0..word(0).unwrap_or(0) {
        let Some(name) = word(at).map(|n| n as usize) else { break };
        let Some(next) = at.checked_add(4).and_then(|a| a.checked_add(name)) else { break };
        let (Some(set), Some(index)) = (word(next), word(next + 4)) else { break };
        out.push((index as i32, remap(set)));
        at = next + 8;
    }
    out
}

/// Authored model file name (zstring bytes) to its archive path.
pub fn archive_path(raw: &[u8]) -> Option<String> {
    let text: String = raw.split(|&b| b == 0).next()?.iter().map(|&b| (b as char).to_ascii_lowercase()).collect();
    let text = text.replace('/', "\\");
    let text = text.trim_start_matches('\\');
    if text.is_empty() {
        return None;
    }
    let root = if text.ends_with(".spt") { "trees\\" } else { "meshes\\" };
    Some(if text.starts_with(root) { text.to_string() } else { format!("{root}{text}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vikki and Vance (000D7845) under Vault19Template (001403A3) with its flags, 0x99.
    #[test]
    fn a_cell_takes_from_its_template_what_its_flags_say() {
        let own = CellLighting { ambient: [31, 27, 24], directional: [34, 21, 13], fog: [58, 47, 35], fog_near: 64.0, fog_far: 6500.0, fog_power: 1.0, directional_rotation_xy: 0, directional_rotation_z: 0 };
        let t = CellLighting { ambient: [40, 40, 40], directional: [100, 100, 60], fog: [60, 50, 35], fog_near: 256.0, fog_far: 4200.0, fog_power: 2.0, directional_rotation_xy: 7, directional_rotation_z: 270 };
        assert_eq!(own.under(&t, 0x99), CellLighting { ambient: [40; 3], fog_near: 256.0, fog_far: 4200.0, ..own });
        assert_eq!(own.under(&t, 0x22), CellLighting { directional: [100, 100, 60], directional_rotation_xy: 7, directional_rotation_z: 270, ..own });
        assert_eq!((own.under(&t, 0), own.under(&t, 0x1ff)), (own, t));
    }

    #[test]
    fn heights_integrate_rows_then_columns() {
        let mut d = vec![0u8; 4 + LAND_VERTS + 3];
        d[0..4].copy_from_slice(&10.0f32.to_le_bytes());
        d[4] = 2; // row 0 starts at 10 + 2
        d[5] = (-1i8) as u8; // then steps west → east
        d[4 + LAND_SIDE] = 3; // row 1 starts at row 0's first value + 3
        let h = decode_heights(&d).unwrap();
        assert_eq!(h[0], 12.0 * 8.0);
        assert_eq!(h[1], 11.0 * 8.0);
        assert_eq!(h[2], 11.0 * 8.0);
        assert_eq!(h[LAND_SIDE], 15.0 * 8.0);
        assert_eq!(h[LAND_SIDE + 1], 15.0 * 8.0);
    }

    #[test]
    fn placed_light_radius_adds_xrds() {
        // RocketLabBasement's lights: base radius 16 with XRDS 134 reach 150; Johnson Nash's
        // room (000D7845) had a lamp with XRDS 121 read as its whole radius.
        let l = Light { radius: 16.0, color: [255; 3], flags: 0, fade: 1.0 };
        assert_eq!(l.placed_radius(134.0), 150.0);
        assert_eq!(l.placed_radius(0.0), 16.0);
        assert_eq!(l.placed_radius(-20.0), 0.0);
        assert!(Light { radius: 0.0, ..l }.shines());
        assert!(!Light { flags: Light::NEGATIVE, ..l }.shines());
    }

    #[test]
    fn model_paths() {
        assert_eq!(archive_path(b"Landscape/Rocks/Rock01.NIF\0").unwrap(), "meshes\\landscape\\rocks\\rock01.nif");
        assert_eq!(archive_path(b"\\meshes\\x.nif\0").unwrap(), "meshes\\x.nif");
        assert_eq!(archive_path(b"WastelandShrub01.spt\0").unwrap(), "trees\\wastelandshrub01.spt");
        assert_eq!(archive_path(b"\0"), None);
    }

    #[test]
    fn rotation_is_clockwise_about_z() {
        let p = Placement {
            form_id: 0,
            sig: *b"REFR",
            base: 0,
            pos: [0.0; 3],
            rot: [0.0, 0.0, std::f32::consts::FRAC_PI_2],
            scale: 1.0,
            enable_parent: 0,
            enable_opposite: false,
            flags: 0,
            primitive: false,
            radius: 0.0,
            emittance: 0,
            imposter: false,
        };
        let m = p.rotation();
        // +x goes to −y under a clockwise quarter turn about z.
        let v = [m[0][0], m[1][0], m[2][0]];
        assert!(v[0].abs() < 1e-6 && (v[1] + 1.0).abs() < 1e-6 && v[2].abs() < 1e-6);
    }
}

/// TREE BNAM: billboard width and height [documented: schemas/fnv/objects.json; the billboard is
/// that size × the reference's scale, foot at the reference: spec-notes/speedtree.md §6].
pub fn tree_billboard_size(r: &RecordData) -> Option<(f32, f32)> {
    if &r.header.sig != b"TREE" {
        return None;
    }
    r.find(b"BNAM").filter(|d| d.len() >= 8).map(|d| (f32_at(&d, 0), f32_at(&d, 4)))
}

/// A TREE's billboard texture: `textures\trees\billboards\<model stem>.dds`
/// [observed: spec-notes/speedtree.md §6].
pub fn tree_billboard_texture(model_path: &str) -> Option<String> {
    let file = model_path.rsplit('\\').next()?;
    let stem = file.strip_suffix(".spt")?;
    Some(format!("textures\\trees\\billboards\\{stem}.dds"))
}

/// LTEX → its TXST (texture set) FormID.
pub fn ltex_texture_set(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<u32> {
    r.find(b"TNAM").filter(|d| d.len() >= 4).map(|d| remap(u32_at(&d, 0)))
}

/// TXST → its base (diffuse) texture path, as an archive path (`textures\...`).
pub fn texture_set_diffuse(r: &RecordData) -> Option<String> {
    texture_set_file(r, b"TX00")
}

/// One of a TXST's files (TX00 diffuse, TX03 glow), as [`texture_set_diffuse`].
pub fn texture_set_file(r: &RecordData, sub: &[u8; 4]) -> Option<String> {
    let raw = r.find(sub).filter(|d| d.first().is_some_and(|&b| b != 0))?;
    let text: String = raw.split(|&b| b == 0).next()?.iter().map(|&b| (b as char).to_ascii_lowercase()).collect();
    let text = text.replace('/', "\\");
    let text = text.trim_start_matches('\\');
    Some(if text.starts_with("textures\\") { text.to_string() } else { format!("textures\\{text}") })
}

/// A light (LIGH DATA and FNAM) [documented: xEdit field names].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub radius: f32,
    pub color: [u8; 3],
    pub flags: u32,
    /// FNAM "Fade value", read as a brightness multiplier [hypothesis: NVForever world.md].
    pub fade: f32,
}

impl Light {
    pub const NEGATIVE: u32 = 0x4;
    pub const OFF_BY_DEFAULT: u32 = 0x20;
    pub const SPOT: u32 = 0x200;

    /// Lights that add light where they stand when the cell loads (their reach is
    /// `placed_radius`).
    pub fn shines(&self) -> bool {
        self.flags & (Self::NEGATIVE | Self::OFF_BY_DEFAULT) == 0
    }

    /// The reach of this light placed with XRDS `xrds` (0 when the reference has none): its own
    /// radius plus the reference's, never below 0.
    // TESObjectREFR::GetRadius (@fnv 0x00568cb0, decomp fallout_shared/tesobjectrefr.cpp): for a
    // LIGH base, the base's DATA radius + the reference's ExtraRadius (XRDS); TESObjectLIGH::GenDynamic
    // (@fnv 0x0050d810, fallout_shared/teslight.cpp) gives the light that radius. NVForever
    // world.md §8 "Placed light radius" (`fnv_world::lighting::placed_light_radius`): max(0, base + XRDS).
    pub fn placed_radius(&self, xrds: f32) -> f32 {
        (self.radius + xrds).max(0.0)
    }
}

/// The weathers a region lists with their chances (RDWT, laid out as a climate's WLST:
/// weather, chance, global) [documented: xEdit].
pub fn region_weathers(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Vec<(u32, u32)> {
    if &r.header.sig != b"REGN" {
        return Vec::new();
    }
    r.find(b"RDWT").map_or(Vec::new(), |d| d.chunks_exact(12).map(|w| (remap(u32_at(w, 0)), u32_at(w, 4))).filter(|w| w.0 != 0).collect())
}

/// What a region with a list of imposters shows: its worldspace, its areas' corners and the
/// references (RDID after an RDAT of type 8) [`fnv_world::imposter::ImposterRegions::build`].
pub fn region_imposters(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<(u32, Vec<Vec<[f32; 2]>>, Vec<u32>)> {
    if &r.header.sig != b"REGN" || r.header.flags & ref_flags::DELETED != 0 {
        return None;
    }
    let (mut world, mut areas, mut refs, mut kind) = (0, Vec::new(), Vec::new(), 0);
    r.visit(|sig, d| match sig {
        b"WNAM" if d.len() >= 4 => world = remap(u32_at(d, 0)),
        b"RPLD" => areas.push(d.chunks_exact(8).map(|c| [f32_at(c, 0), f32_at(c, 4)]).collect::<Vec<_>>()),
        b"RDAT" if d.len() >= 4 => kind = u32_at(d, 0),
        b"RDID" if kind == 8 => refs.extend(d.chunks_exact(4).map(|c| remap(u32_at(c, 0)))),
        _ => {}
    });
    areas.retain(|a| a.len() >= 3);
    (!refs.is_empty()).then_some((world, areas, refs))
}

pub fn light(r: &RecordData) -> Option<Light> {
    if &r.header.sig != b"LIGH" {
        return None;
    }
    let d = r.find(b"DATA").filter(|d| d.len() >= 16)?;
    Some(Light {
        radius: u32_at(&d, 4) as f32,
        color: [d[8], d[9], d[10]],
        flags: u32_at(&d, 12),
        fade: r.find(b"FNAM").filter(|f| f.len() >= 4).map_or(1.0, |f| f32_at(&f, 0)),
    })
}
