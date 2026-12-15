//! The HUD's breath meter model (`BreathMeter` of `menus\main\hud_main_menu.xml`:
//! `Interface\HUD\AirTimer01.NIF`, its sequence `Forward`), read as NVForever's
//! engine/nvf-play/src/hud_breath.rs `MeterModel::read` reads it: flat squares cut from
//! `air_meter.dds` in the model's x–z plane (the word "O2" and sixteen ticks round it), and
//! the sequence's vis keys that switch the ticks off one by one.
//!
//! Written to `ui/hud/air_meter.txt` with the texture as `ui/hud/air_meter.dds`:
//! `length <seconds>`, then a line a piece:
//! `piece <node> <cx> <cy> <w> <h> <angle> <u0> <v0> <u1> <v1> [<time>:<0|1> ...]`
//! (model units, x right and y up; the angle in radians anticlockwise; the texture's part
//! with its top left at (u0, v0); the node's vis keys, none for always shown).

use crate::Out;
use fnv_nif::scene::{mesh_data, scene_objects, Decoded};
use glam::{Mat3, Vec2, Vec3};
use std::collections::HashMap;

const MODEL: &str = r"meshes\interface\hud\airtimer01.nif";
const SEQUENCE: &str = "Forward";

/// A quad's four corners and texture coordinates as a turned square: centre, size along the
/// texture's u and v, angle, and the texture part (min, max) [NVForever hud_breath.rs
/// `quad`].
fn quad(p: &[Vec2], t: &[Vec2]) -> Option<(Vec2, Vec2, f32, Vec2, Vec2)> {
    if p.len() != 4 || t.len() != 4 {
        return None;
    }
    let centre = p.iter().copied().sum::<Vec2>() / 4.0;
    let lo = t.iter().copied().fold(Vec2::INFINITY, Vec2::min);
    let hi = t.iter().copied().fold(Vec2::NEG_INFINITY, Vec2::max);
    let corner = |u: f32, v: f32| (0..4).min_by(|&a, &b| (t[a] - Vec2::new(u, v)).length().total_cmp(&(t[b] - Vec2::new(u, v)).length()));
    let (tl, tr, bl) = (corner(lo.x, lo.y)?, corner(hi.x, lo.y)?, corner(lo.x, hi.y)?);
    let right = p[tr] - p[tl];
    let down = p[bl] - p[tl];
    Some((centre, Vec2::new(right.length(), down.length()), right.y.atan2(right.x), lo, hi))
}

pub fn cook(out: &mut Out) -> String {
    let Some(bytes) = out.vfs.read(MODEL) else { return format!("air meter: missing {MODEL}") };
    let schema = out.schema.clone();
    let Ok(f) = fnv_nif::NifFile::parse(&bytes, Some(&schema)) else { return "air meter: unreadable model".into() };
    let dec = Decoded::new(&f, &bytes, &schema);
    let objects = scene_objects(&f, &dec);
    let by_block: HashMap<usize, usize> = objects.iter().enumerate().map(|(i, o)| (o.block, i)).collect();
    // Object i's transform to the root: v' = R v s + t, the rotation stored by rows.
    let to_root = |mut i: usize| {
        let (mut m, mut t) = (Mat3::IDENTITY, Vec3::ZERO);
        loop {
            let o = &objects[i];
            let r = Mat3::from_cols_array(&o.transform.rotation).transpose() * o.transform.scale;
            t = r * t + Vec3::from_array(o.transform.translation);
            m = r * m;
            match o.parent.and_then(|p| by_block.get(&p)) {
                Some(&p) => i = p,
                None => return (m, t),
            }
        }
    };
    let seq = fnv_nif::anim::sequences(&f, &dec).into_iter().find(|s| s.name.as_deref() == Some(SEQUENCE));
    let Some(seq) = seq else { return format!("air meter: no sequence {SEQUENCE}") };
    let keys: HashMap<String, Vec<(f32, bool)>> = seq.tracks.iter().filter_map(|t| Some((t.node_name.clone()?, t.bools.as_ref()?.keys.clone()))).collect();
    let mut lines = format!("length {}\n", seq.stop_time - seq.start_time);
    let mut texture = None;
    let mut pieces = 0;
    for (i, o) in objects.iter().enumerate().filter(|(_, o)| !o.is_node) {
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let Some(data) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mesh = mesh_data(data);
        let Some(uvs) = mesh.uv_sets.first() else { continue };
        let (m, t) = to_root(i);
        let corners: Vec<Vec2> = mesh.positions.iter().map(|p| m * Vec3::from_array(*p) + t).map(|w| Vec2::new(w.x, w.z)).collect();
        let uvs: Vec<Vec2> = uvs.iter().map(|c| Vec2::from_array(*c)).collect();
        let Some((c, size, angle, lo, hi)) = quad(&corners, &uvs) else { continue };
        let tex = shape.refs("properties").unwrap_or_default().iter().filter_map(|&p| dec.get(p)).find_map(|p| p.text("file_name").filter(|s| !s.is_empty()).map(str::to_string));
        if texture.is_none() {
            texture = tex;
        }
        let node = o.parent.and_then(|p| by_block.get(&p)).and_then(|&p| objects[p].name.clone()).unwrap_or_default();
        lines += &format!("piece {} {} {} {} {} {} {} {} {} {}", node.replace(' ', "_"), c.x, c.y, size.x, size.y, angle, lo.x, lo.y, hi.x, hi.y);
        for (k, v) in keys.get(&node).map(Vec::as_slice).unwrap_or_default() {
            lines += &format!(" {k}:{}", u8::from(*v));
        }
        lines.push('\n');
        pieces += 1;
    }
    let Some(texture) = texture else { return "air meter: no texture".into() };
    let path = texture.to_ascii_lowercase().replace('/', "\\");
    let path = if path.starts_with("textures\\") { path } else { format!("textures\\{path}") };
    let Some(dds) = out.vfs.read(&path) else { return format!("air meter: missing {path}") };
    let dir = out.dir.join("ui").join("hud");
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("air_meter.txt"), lines)).and_then(|_| std::fs::write(dir.join("air_meter.dds"), dds)) {
        return format!("air meter: {e}");
    }
    format!("air meter: {pieces} pieces, {} keyed, texture {path}", keys.len())
}
