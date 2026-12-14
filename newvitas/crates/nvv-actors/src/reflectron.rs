//! The RobCo Reflectron, the machine the race menu is shown on (`FORenderedMenuRaceSex`):
//! its model with its texture and the measures of its menu (`menus\chargen\race_sex_menu.xml`)
//! into `actors/reflectron.bin` [the port of it in the user's newvegas-vita project,
//! `creator_menu.rs`, is where the parts' meanings come from: `Screen:0` both screens,
//! `Object03:1` the right one's glare, `SexBtn:0` … its four buttons, `SexGlow:0` … their
//! lamps].
//!
//! The file: `NVRF`, u32 parts, then per part: u8 name length, name; u8 alpha (0 opaque,
//! 1 test, 2 blend, 3 add), u8 threshold; u8 texture length, the cooked texture's name;
//! u32 vertices (x y z u v f32, r g b a u8); u32 indices, u16 each.

use crate::Out;

const MODEL: &str = r"meshes\terminals\nv_reflectron_ui.nif";
/// The menu's background, which the screen shows in the terminal's colour.
const BACKGROUND: &str = r"textures\interface\shared\background\pipboy.dds";

pub fn cook(out: &mut Out) -> String {
    let Some(bytes) = out.vfs.read(MODEL) else { return format!("reflectron: missing {MODEL}") };
    let parts = match nvv_mesh::extract_overlay(&bytes, &out.schema) {
        Ok(p) => p,
        Err(e) => return format!("reflectron: {e}"),
    };
    let mut b = b"NVRF".to_vec();
    b.extend((parts.len() as u32 + 1).to_le_bytes());
    let name = |b: &mut Vec<u8>, s: &str| {
        let s = &s.as_bytes()[..s.len().min(255)];
        b.push(s.len() as u8);
        b.extend(s);
    };
    let mut verts = 0;
    for p in &parts {
        name(&mut b, &p.name);
        // NiAlphaProperty flags: bit 0 blend, bits 5-8 its destination factor (0: ONE),
        // bit 9 test [documented: nif.xml].
        let (mode, threshold) = match p.alpha {
            Some((f, t)) if f & 1 != 0 => (if (f >> 5) & 0xF == 0 { 3 } else { 2 }, t),
            Some((f, t)) if f & 0x200 != 0 => (1, t),
            _ => (0, 0),
        };
        b.extend([mode, threshold]);
        let tex = p.texture.as_deref().and_then(|t| out.texture(t)).unwrap_or_default();
        name(&mut b, &tex);
        b.extend((p.positions.len() as u32).to_le_bytes());
        for (i, v) in p.positions.iter().enumerate() {
            let uv = p.uvs.get(i).copied().unwrap_or_default();
            for f in [v[0], v[1], v[2], uv[0], uv[1]] {
                b.extend(f.to_le_bytes());
            }
            let mut c = p.colors.get(i).copied().unwrap_or([255; 4]);
            if !p.vertex_alpha {
                c[3] = 255;
            }
            b.extend(c);
        }
        b.extend((p.indices.len() as u32).to_le_bytes());
        for i in &p.indices {
            b.extend((*i as u16).to_le_bytes());
        }
        verts += p.positions.len();
    }
    // The menu's background, as a part without a shape.
    name(&mut b, "background");
    b.extend([0, 0]);
    let tex = out.texture(BACKGROUND).unwrap_or_default();
    name(&mut b, &tex);
    b.extend([0u8; 8]);
    out.write("", "reflectron.bin", &b);
    format!("reflectron: {} shapes, {verts} vertices; {}", parts.len(), parts.iter().map(|p| format!("{} {:?} {:?}", p.name, p.alpha, p.texture.as_deref().unwrap_or("-"))).collect::<Vec<_>>().join("; "))
}
