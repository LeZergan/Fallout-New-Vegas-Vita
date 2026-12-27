//! The player's weapon (`--weapon <WEAP Editor ID>`): its model as a one-bone actor model
//! (`actors/models`, every vertex on palette slot 0), its numbers from NVForever's
//! `fnv_combat::data::WeaponStats`, and its sounds, into `weapon/weapon.txt`:
//!
//! - `name <text>`, `model <file>`, `damage <per shot>`, `clip <rounds>`,
//!   `delay <seconds between shots>`, `reload <seconds>`, `range <units>`, `ammo <abbrev>`
//! - `sound <fire|dry|equip|reload1..4> <file,...>` (files under `sound/`, one picked at random)

use crate::{sound_files, Out};
use fnv_esm::LoadOrder;
use fnv_esm::Schema;
use nvv_cooked::actors::{self as fmt, ActorBatch, ModelFile};
use nvv_mesh::Alpha;
use std::collections::HashMap;

fn cstr(d: &[u8]) -> String {
    d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect()
}

/// Editor ID of a record.
fn edid_of(rec: &fnv_esm::Record) -> Option<String> {
    rec.subrecords().ok()?.iter().find(|s| &s.sig == b"EDID").map(|s| cstr(&s.data))
}

/// A weapon's model (`MODL`, relative to `meshes\`) as a one-bone actor model in
/// `actors/models`; its file name.
pub fn weapon_model(out: &mut Out, modl: &str) -> Result<String, String> {
    weapon_model_with(out, modl, false)
}

/// [`weapon_model`]; `additive`: every batch drawn adding its light (alpha 3, a muzzle
/// flash's: its NiAlphaProperty blends one onto the picture).
pub fn weapon_model_with(out: &mut Out, modl: &str, additive: bool) -> Result<String, String> {
    model_glowing(out, modl, if additive { Glow::All } else { Glow::None })
}

/// Which batches of a model are drawn adding their light.
#[derive(Clone, Copy, PartialEq)]
pub enum Glow {
    None,
    All,
    /// The blended ones (a plasma bolt's glow, a missile's flame): the game blends them
    /// onto the picture adding their light [hypothesis: their NiAlphaProperty's source and
    /// destination are both one].
    Blended,
}

/// [`weapon_model_with`] with a choice of glowing batches.
pub fn model_glowing(out: &mut Out, modl: &str, glow: Glow) -> Result<String, String> {
    model_with_bounds(out, modl, glow).map(|m| m.0)
}

/// [`model_glowing`], with the model's bounds (min, max, model units).
pub fn model_with_bounds(out: &mut Out, modl: &str, glow: Glow) -> Result<(String, [f32; 3], [f32; 3]), String> {
    model_swapped(out, modl, glow, &[])
}

/// A model cooked: its file, its bounds, and the parts of it that move.
#[derive(Clone)]
pub struct Made(String, [f32; 3], [f32; 3], Option<std::sync::Arc<crate::weapon_motion::Rig>>);

/// [`model_with_bounds`] with the record's texture swaps. Made once: a weapon's variants, and
/// the view and the hand, show the same models.
pub fn model_swapped(out: &mut Out, modl: &str, glow: Glow, swaps: &[nvv_mesh::swaps::Swap]) -> Result<(String, [f32; 3], [f32; 3]), String> {
    let key = format!("{}|{}|{}", modl.to_ascii_lowercase().replace('/', "\\"), glow as u8, nvv_mesh::swaps::key(swaps));
    let made = out.made.clone();
    let Made(name, min, max, rig) = made.models.get(key, || make_model(out, modl, glow, swaps))?;
    if let Some(rig) = rig {
        out.weapon_rigs.insert(name.clone(), rig);
    }
    Ok((name, min, max))
}

fn make_model(out: &mut Out, modl: &str, glow: Glow, swaps: &[nvv_mesh::swaps::Swap]) -> Result<Made, String> {
    let additive = glow == Glow::All;
    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
    let bytes = out.vfs.read(&path).ok_or_else(|| format!("missing {path}"))?;
    // What people hold while an idle plays is moved by that idle's clip.
    let held = path.starts_with("meshes\\animobjects\\");
    let mut rig = crate::weapon_motion::Rig { every: held, ..Default::default() };
    let mut slots = Vec::new();
    let weapon = (held || path.starts_with("meshes\\weapons\\")) && glow == Glow::None;
    let model = if additive {
        nvv_mesh::extract_flash(&bytes, &out.schema)
    } else {
        nvv_mesh::extract_parts(&bytes, &out.schema, &HashMap::new(), swaps, |shape, nodes| {
            if weapon { slots.push(rig.slot(shape, nodes)); }
        })
    }.map_err(|e| e.to_string())?;
    eprintln!("weapon model {path}: {} parts, {} triangles, bounds {:?} .. {:?}", model.parts.len(), model.triangle_count(), model.min, model.max);

    // One bone: palette slot 0 is bone 0, which the game leaves at identity.
    let mut file = ModelFile { palette: vec![0], min: model.min, max: model.max, ..Default::default() };
    let mut tex_index: HashMap<String, u16> = HashMap::new();
    let mut batch_of: HashMap<(u16, u8, u8), usize> = HashMap::new();
    for (part, p) in model.parts.iter().enumerate() {
        let tex = match p.texture.as_deref().and_then(|t| out.texture(t)) {
            Some(name) => *tex_index.entry(name.clone()).or_insert_with(|| {
                file.textures.push(name);
                (file.textures.len() - 1) as u16
            }),
            None => u16::MAX,
        };
        let (alpha, aref) = match p.alpha.unwrap_or(Alpha::Opaque) {
            _ if additive => (3, 0),
            Alpha::Opaque => (0, 0),
            Alpha::Test(t) => (1, t),
            Alpha::Blend if glow == Glow::Blended => (3, 0),
            Alpha::Blend => (2, 0),
            Alpha::Add => (4, 0),
            Alpha::Multiply => (5, 0),
        };
        let key = (tex, alpha, aref);
        let n = p.positions.len();
        let i = match batch_of.get(&key) {
            Some(&i) if file.batches[i].vertices.len() / fmt::VERTEX_BYTES + n <= u16::MAX as usize => i,
            _ => {
                file.batches.push(ActorBatch { texture: tex, alpha, alpha_ref: aref, vertices: Vec::new(), indices: Vec::new() });
                batch_of.insert(key, file.batches.len() - 1);
                file.batches.len() - 1
            }
        };
        let b = &mut file.batches[i];
        let base = (b.vertices.len() / fmt::VERTEX_BYTES) as u16;
        for v in 0..n {
            let nrm = p.normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0]);
            let uv = p.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
            let c = p.colors.get(v).copied().unwrap_or([255; 4]);
            fmt::pack_vertex(&mut b.vertices, p.positions[v], nrm, uv, c, [slots.get(part).copied().unwrap_or(0), 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
        }
        b.indices.extend(p.indices.iter().map(|&i| base + i as u16));
    }
    let tag = match glow {
        Glow::None => "",
        Glow::All => "|add",
        Glow::Blended => "|glow",
    };
    let model_name = format!("{}.nvm", crate::short_hash(&format!("weapon|{path}{tag}{}", nvv_mesh::swaps::key(swaps))));
    let moves = !rig.chains.is_empty();
    if moves {
        file.palette = (0..=rig.chains.len() as u16).collect();
        out.write_packed("models", &crate::weapon_motion::model_file(&model_name), file.clone());
        // Keep the original rigid file usable by pickups and older executables.
        file.palette.truncate(1);
        for b in &mut file.batches {
            for vertex in b.vertices.chunks_exact_mut(fmt::VERTEX_BYTES) {
                vertex[28] = 0;
            }
        }
    }
    out.write_packed("models", &model_name, file);

    Ok(Made(model_name, model.min, model.max, moves.then(|| rig.into())))
}

/// Cooks the weapon `edid`; returns the lines written.
pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out, edid: &str, listing: &[String]) -> Result<String, String> {
    let forms = fnv_combat::CombatForms::build(lo, schema);
    let id = forms.by_edid(edid).ok_or_else(|| format!("no form {edid}"))?;
    let text = cook_weapon(lo, schema, &forms, out, id, listing)?;
    std::fs::create_dir_all(out.dir.join("weapon")).map_err(|e| e.to_string())?;
    std::fs::write(out.dir.join("weapon").join("weapon.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// Indexes all `SOUN` Editor IDs in `lo` (lowercased -> FormID) once for weapon cooking.
pub fn build_soun_index(lo: &LoadOrder) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"SOUN" {
            continue;
        }
        if let Some(e) = edid_of(r) {
            map.insert(e.to_ascii_lowercase(), g);
        }
    }
    map
}

/// Extracts `sound reload<n>` lines directly from `Sound:` text keys in the cooked reload clip.
pub fn cook_reload_sounds_from_clip(lo: &LoadOrder, out: &mut Out, reload_clip: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    cook_clip_sounds(lo, out, reload_clip, "reload", soun_edids, listing)
}

/// The sounds clip `clip` names in its `Sound:` text keys, as `sound <kind><n>` lines, and
/// when they are due, `fp_<kind>_sounds <t1>,<t2>` in seconds of the clip: the engine plays
/// them as the clip passes the keys (fallout/ai/animation.cpp, the `Sound:` keys).
pub fn cook_clip_sounds(lo: &LoadOrder, out: &mut Out, clip: &str, kind: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let mut keys = out.clip_sound_keys(clip);
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cache = HashMap::new();
    let mut text = String::new();
    let mut times: Vec<String> = Vec::new();
    for (t, name) in keys {
        let Some(&g) = soun_edids.get(&name.to_ascii_lowercase()) else { continue };
        let Some(files) = sound_files(lo, out, g, &mut cache, listing) else { continue };
        let files = files.splitn(3, ' ').nth(2).unwrap_or("");
        if files.is_empty() { continue; }
        times.push(format!("{t:.3}"));
        text += &format!("sound {kind}{} {files}\n", times.len());
        if times.len() == 4 { break; }
    }
    if !times.is_empty() { text += &format!("fp_{kind}_sounds {}\n", times.join(",")); }
    text
}

/// A thrown weapon's throw (`sound fire`): its WEAP names none, the attack clip's `Sound:`
/// text key does (`WPNThrowKnifeAttack`; NVForever fnv-actor anim_sounds.rs: the sounds clips
/// name in their text keys), the first-person clip's, else the third-person one's.
pub fn cook_throw_sound(lo: &LoadOrder, out: &mut Out, clips: &[&str], soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let mut cache = HashMap::new();
    for clip in clips {
        let mut keys = out.clip_sound_keys(clip);
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, name) in keys {
            let Some(&g) = soun_edids.get(&name.to_ascii_lowercase()) else { continue };
            if let Some(files) = sound_files(lo, out, g, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("");
                if !files.is_empty() {
                    return format!("sound fire {files}\n");
                }
            }
        }
    }
    String::new()
}

/// Fallback reload sound lookup using `SOUN` Editor IDs when `.kf` `Sound:` keys were absent.
pub fn cook_reload_sounds_fallback(lo: &LoadOrder, out: &mut Out, edid: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let stem = edid.to_ascii_lowercase().replace("weapnv", "").replace("weap", "").replace("pistol", "");
    if stem.is_empty() {
        return String::new();
    }
    let mut reload: Vec<(String, u32)> = soun_edids
        .iter()
        .filter(|(l, _)| l.contains("reload") && l.contains(&stem))
        .map(|(l, &g)| (l.clone(), g))
        .collect();
    reload.sort();
    let mut cache = HashMap::new();
    let mut text = String::new();
    for (k, (_, g)) in reload.iter().take(4).enumerate() {
        if let Some(files) = sound_files(lo, out, *g, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("");
            if !files.is_empty() {
                text += &format!("sound reload{} {files}\n", k + 1);
            }
        }
    }
    text
}

/// The `weapon.txt` lines of weapon `id` (its model cooked on the way).
pub fn cook_weapon(lo: &LoadOrder, schema: &Schema, forms: &fnv_combat::CombatForms, out: &mut Out, id: fnv_sim::FormId, listing: &[String]) -> Result<String, String> {
    let soun_edids = build_soun_index(lo);
    let mut t = cook_weapon_with(lo, schema, forms, out, id, listing, &soun_edids)?;
    if let Some((_, rec)) = fnv_world::fields::winner(lo, id.0) {
        let edid = edid_of(rec).unwrap_or_else(|| format!("{:08X}", id.0));
        t += &cook_reload_sounds_fallback(lo, out, &edid, &soun_edids, listing);
    }
    Ok(t)
}

/// Same as [`cook_weapon`], without fallback reload scanning (callers add clip keys first).
pub fn cook_weapon_with(lo: &LoadOrder, schema: &Schema, forms: &fnv_combat::CombatForms, out: &mut Out, id: fnv_sim::FormId, listing: &[String], _soun_edids: &HashMap<String, u32>) -> Result<String, String> {
    let w = forms.weapons.get(&id).ok_or_else(|| format!("{:08X} is not a weapon", id.0))?;
    let (pi, rec) = fnv_world::fields::winner(lo, id.0).ok_or("no record")?;
    let edid = edid_of(rec).unwrap_or_else(|| format!("{:08X}", id.0));
    let edid = edid.as_str();
    let subs = rec.subrecords().map_err(|e| e.to_string())?;
    if std::env::var("NVV_DEBUG_WEAPON").is_ok() {
        eprintln!("WEAP {:08X} subrecords: {:?}", id.0, subs.iter().map(|s| String::from_utf8_lossy(&s.sig).to_string()).collect::<Vec<_>>());
        eprintln!("{w:#?}");
    }
    let modl = subs.iter().find(|s| &s.sig == b"MODL").map(|s| cstr(&s.data)).filter(|m| !m.trim().is_empty());
    // Fists, and the unarmed weapons worn on the hands (brass knuckles, gauntlets, gloves:
    // no MODL, the hands' look from their biped list BIPL, a ground model in MOD4) hold
    // nothing: they punch with the fists' clips and their own numbers (17 were left out
    // as "no MODL", 2026-12-03).
    let unarmed = w.anim_type.as_deref().is_some_and(|a| a.starts_with("Hand to Hand"));
    let model_name = match modl.as_deref() {
        // A creature's built-in weapon is a part of its body: nothing to hold.
        Some(_) if w.embedded => None,
        Some(m) => Some(model_swapped(out, m, Glow::None, &crate::to_swaps(&fnv_world::alt_textures::alt_textures_of(lo, schema, id.0, b"MODL")))?.0),
        None if id.0 == 0x0000_01F4 || unarmed || w.embedded => None,
        None => return Err("no MODL".into()),
    };

    // Seconds between shots: an automatic weapon's fire rate, else the attack shots a second
    // (DNAM), else a stand-in [hypothesis: the game also scales by the attack animation].
    let delay = if w.automatic && w.fire_rate > 0.0 {
        1.0 / w.fire_rate
    } else if w.attack_shots_per_sec > 0.0 {
        1.0 / w.attack_shots_per_sec
    } else {
        0.35
    };
    let ammo = w.ammo.and_then(|a| forms.ammo.get(&a).or_else(|| forms.form_lists.get(&a)?.iter().find_map(|x| forms.ammo.get(x))));
    let abbrev = ammo.and_then(|a| a.abbrev.clone().or(a.short_name.clone())).unwrap_or_default();
    let name = w.name.clone().unwrap_or_else(|| edid.to_string());
    let mut text = format!(
        "name {}\n",
        name.trim()
    );
    if let Some(m) = &model_name {
        text += &format!("model {m}\n");
    }
    // Its look with its mods on (MWD1 to MWD7: the models of mod 1, 2, 1+2, 3, 1+3, 2+3 and
    // all three [documented: xEdit WEAP]; NVForever `Weapon::modded_model`): each cooked as
    // the plain one, with its own sights (a scope moves them).
    if model_name.is_some() {
        for k in 1..=7u8 {
            let sig = [b'M', b'W', b'D', b'0' + k];
            let Some(path) = subs.iter().find(|s| s.sig == sig).map(|s| cstr(&s.data)).filter(|m| !m.trim().is_empty()) else { continue };
            let Ok(m) = weapon_model(out, &path) else { continue };
            text += &format!("model_mod {k} {m}\n");
            let full = format!("meshes\\{}", path.to_ascii_lowercase().replace('/', "\\"));
            if let Some(t) = out.vfs.read(&full).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["##SightingNode", "SightingNode"])) {
                text += &format!("sighting_mod {k} {:.3} {:.3} {:.3}\n", t.translation[0], t.translation[1], t.translation[2]);
            }
        }
        // In the player's own view another form is held, WNAM (WNM1 to WNM7 with its mods): a
        // STAT, mostly of the same model with sharper textures (MODS: 1024 px against the
        // 256 px or less others see), sometimes of a model of its own
        // [TESObjectWEAP::GetFirstPersonModel, documented: xEdit WEAP; NVForever
        // `Weapon::model_for`].
        for k in 0..=7u8 {
            let sig = if k == 0 { *b"WNAM" } else { [b'W', b'N', b'M', b'0' + k] };
            let Some(form) = subs.iter().find(|s| s.sig == sig).and_then(|s| s.data.get(..4).map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]))).and_then(|f| fnv_world::fields::global(lo, pi, f)) else { continue };
            let Some(path) = fnv_world::fields::winner(lo, form).and_then(|(_, r)| r.subrecords().ok()).and_then(|s| s.iter().find(|s| &s.sig == b"MODL").map(|s| cstr(&s.data))).filter(|m| !m.trim().is_empty()) else { continue };
            let swaps = crate::to_swaps(&fnv_world::alt_textures::alt_textures_of(lo, schema, form, b"MODL"));
            let Ok((m, ..)) = model_swapped(out, &path, Glow::None, &swaps) else { continue };
            text += &if k == 0 { format!("fp_model {m}\n") } else { format!("fp_model_mod {k} {m}\n") };
        }
    }
    text += &format!(
        "damage {}\nclip {}\ndelay {delay:.3}\nreload {:.2}\nrange {:.0}\nammo {}\n",
        w.base_damage,
        w.clip_size.max(1),
        if w.reload_time > 0.0 { w.reload_time } else { 2.0 },
        if w.max_range > 0.0 { w.max_range } else { 6000.0 },
        abbrev.trim()
    );
    // The ammunition it takes, by FormID (the AMMO, or each of its FLST's): the Vita counts
    // them in NVForever's inventory (phase 5).
    let ids: Vec<String> = match w.ammo {
        Some(a) if forms.ammo.contains_key(&a) => vec![format!("{:08X}", a.0)],
        Some(a) => forms.form_lists.get(&a).map(|l| l.iter().filter(|x| forms.ammo.contains_key(x)).map(|x| format!("{:08X}", x.0)).collect()).unwrap_or_default(),
        None => Vec::new(),
    };
    if !ids.is_empty() {
        text += &format!("ammo_ids {}
", ids.join(","));
    }
    // The zoom down the sights: the weapon's own Sight FOV (WEAP DNAM) [documented: xEdit].
    if w.sight_fov > 0.0 {
        text += &format!("sight_fov {:.1}
", w.sight_fov);
    }
    // True iron sights: where the eye goes down the sights, the model's `##SightingNode`
    // (`SightingNode` on 18 guns) in the model's space; the barrel looks along the model's
    // +X [observed by NVForever: engine/nvforever/src/iron_sights.rs].
    if let Some(modl_str) = modl.as_deref() {
        let path = format!("meshes\\{}", modl_str.to_ascii_lowercase().replace('/', "\\"));
        if let Some(t) = out.vfs.read(&path).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["##SightingNode", "SightingNode"])) {
            text += &format!("sighting {:.3} {:.3} {:.3}\n", t.translation[0], t.translation[1], t.translation[2]);
        }
    }

    // Sounds: XNAM shoot 2D, WMS2/WMS1 silenced mod shoot, TNAM no ammo, NAM9 equip, NAM8 unequip.
    let u32_of = |d: &[u8]| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut cache = HashMap::new();
    let mut add = |kind: &str, soun: Option<u32>, out: &mut Out, text: &mut String| {
        let Some(s) = soun else { return };
        if let Some(files) = sound_files(lo, out, s, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
            if !files.is_empty() {
                *text += &format!("sound {kind} {files}\n");
            }
        }
    };
    let sub = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).and_then(|s| u32_of(&s.data)).and_then(|f| fnv_world::fields::global(lo, pi, f));
    add("fire", sub(b"XNAM"), out, &mut text);
    add("fire_silenced", sub(b"WMS2").or_else(|| sub(b"WMS1")), out, &mut text);
    add("dry", sub(b"TNAM"), out, &mut text);
    add("equip", sub(b"NAM9"), out, &mut text);
    add("unequip", sub(b"NAM8"), out, &mut text);
    Ok(text)
}

/// The texture of an effect model (an impact's particles): the first `.dds` path its file
/// names (particle systems are not shapes [`nvv_mesh::extract`] reads).
fn first_texture(bytes: &[u8]) -> Option<String> {
    textures_in(bytes).into_iter().next()
}

/// Every `.dds` path an effect model's file names, in order, each once.
fn textures_in(bytes: &[u8]) -> Vec<String> {
    let low: Vec<u8> = bytes.iter().map(|b| b.to_ascii_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    for (at, _) in low.windows(4).enumerate().filter(|(_, w)| *w == b".dds") {
        let mut start = at;
        while start > 0 && (low[start - 1].is_ascii_alphanumeric() || b"\\/_-. ".contains(&low[start - 1])) {
            start -= 1;
        }
        let s = String::from_utf8_lossy(&bytes[start..at + 4]).trim().to_string();
        if let Some(t) = nvv_mesh::normalize_texture(&s) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// An explosion's fireball among its model's textures: the first named for fire, else the
/// first that is not smoke or dust, else the first.
fn fireball_texture(bytes: &[u8]) -> Option<String> {
    let all = textures_in(bytes);
    let fire = |t: &&String| ["fire", "flame", "explo", "blast", "burst", "flash"].iter().any(|k| t.contains(k));
    let dull = |t: &&String| ["smoke", "dust", "dirt", "debris", "decal", "scorch"].iter().any(|k| t.contains(k));
    all.iter().find(fire).or_else(|| all.iter().find(|t| !dull(t))).or(all.first()).cloned()
}

/// The weapon's muzzle flash and impacts, as lines of `weapon/<id>.txt`:
/// - `muzzle <model> <seconds> <rotation 9> <translation 3> <scale>`: its projectile's
///   flash model (PROJ NAM1, drawn adding its light) and how long it shows, placed by the
///   weapon model's `ProjectileNode`, else `##ProjectileNode` (the gatling laser, the plasma
///   caster) [decomp tesobjectweap.cpp TESObjectWEAP::GetFireNode @fnv 0x00525700];
/// - `impact <material> <texture> <seconds>`: the texture of the impact its data set
///   (IPDS) has for organic, stone, dirt, metal and wood (the IPCT's model's particles).
/// - `projectile <PROJ id> <model|-> <kind> [billboard]`: a shot that flies (not hitscan),
///   its model (PROJ MODL, its blended batches glowing; `billboard` when flat, turned to the
///   view) and its PROJ type (Missile, Lobber, Flame);
/// - `explosion <EXPL id> <texture|-> <radius>` and `sound explode <files>`: what it sets
///   off, the texture of the EXPL's model (its fireball's particles) and its sound (SNAM);
/// - `thrown`: a weapon thrown or laid from the hand (grenades, dynamite, spears, mines), its own
///   ammunition (`ammo_ids` itself), each throw from the next in the hand.
#[allow(clippy::too_many_arguments)]
pub fn weapon_fx(lo: &LoadOrder, combat: &fnv_combat::CombatForms, fx: &fnv_combat::fx::FxForms, out: &mut Out, id: fnv_sim::FormId, w: &fnv_combat::data::WeaponStats, modl: &str, listing: &[String]) -> String {
    let mut text = String::new();
    let chain = combat.chain_with(id, w, None);
    let thrown = w.anim_type.as_deref().is_some_and(|a| fnv_sim::forms::THROWN_ANIM_TYPES.contains(&a));
    if thrown {
        text += &format!("thrown\nammo_ids {:08X}\nclip 1\nreload 0.30\n", id.0);
    }
    if let Some((pid, p)) = chain.projectile.and_then(|p| Some((p, combat.projectiles.get(&p)?))) {
        if !p.has("Hitscan") && !matches!(p.kind.as_deref(), Some("Beam") | Some("Continuous Beam")) {
            let model = p.model.as_deref().filter(|m| !m.trim().is_empty()).and_then(|m| match model_glowing(out, m, Glow::Blended) {
                Ok(n) => Some(n),
                Err(e) => {
                    eprintln!("projectile model {m}: {e}");
                    None
                }
            });
            // A flat model (the plasma bolt's quad) is a sprite the game turns to face the
            // view [observed: plasmaprojectile02.nif is 4 triangles in its XY plane].
            let flat = p
                .model
                .as_deref()
                .and_then(|m| out.vfs.read(&format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\"))))
                .and_then(|b| nvv_mesh::extract(&b, &out.schema).ok())
                .is_some_and(|m| {
                    let ext = [m.max[0] - m.min[0], m.max[1] - m.min[1], m.max[2] - m.min[2]];
                    // No thickness, and wide both ways (a spear is thin, not flat).
                    ext[2] < 0.02 * ext[0].max(ext[1]) && ext[0].min(ext[1]) > 0.3 * ext[0].max(ext[1])
                });
            text += &format!("projectile {:08X} {} {}{}\n", pid.0, model.as_deref().unwrap_or("-"), p.kind.as_deref().unwrap_or("Missile").replace(' ', "_"), if flat { " billboard" } else { "" });
        }
    }
    if let Some((eid, e)) = chain.explosion.and_then(|x| Some((x, combat.explosions.get(&x)?))) {
        let efx = fx.explosions.get(&eid);
        let tex = efx.and_then(|f| f.model.as_deref()).and_then(|m| {
            let path = format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\"));
            let b = out.vfs.read(&path)?;
            eprintln!("explosion {:08X} {path}: textures {:?}", eid.0, textures_in(&b));
            fireball_texture(&b)
        });
        // The fireball textures are flipbooks two frames high, as many across as the
        // picture is wider [observed: grenadeflash01 and fxexplosionburst01 2 x 2 at 64 x 64,
        // fxflamesmallsub01 4 x 2 at 128 x 64].
        let grid = tex.as_ref().and_then(|t| out.vfs.read(t)).filter(|b| b.len() >= 20).map_or((1, 1), |b| {
            let h = u32::from_le_bytes([b[12], b[13], b[14], b[15]]).max(1);
            let w = u32::from_le_bytes([b[16], b[17], b[18], b[19]]).max(1);
            ((2 * w / h).clamp(1, 8), 2)
        });
        let tex = tex.and_then(|t| out.texture(&t));
        text += &format!("explosion {:08X} {} {:.0} {} {}\n", eid.0, tex.as_deref().unwrap_or("-"), e.radius, grid.0, grid.1);
        let mut cache = HashMap::new();
        if let Some(s) = efx.and_then(|f| f.sound_1.or(f.sound_2)) {
            if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound explode {files}\n");
                }
            }
        }
    }
    // A mine's tick while its fuse burns and the sound of disarming it (PROJ DATA
    // sound_countdown, sound_disable: NVForever fx.rs).
    if let Some(pfx) = chain.projectile.and_then(|p| fx.projectiles.get(&p)) {
        let mut cache = HashMap::new();
        for (kind, s) in [("countdown", pfx.sound_countdown), ("disable", pfx.sound_disable)] {
            let Some(s) = s else { continue };
            if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound {kind} {files}\n");
                }
            }
        }
    }
    if let Some(p) = chain.projectile.and_then(|p| combat.projectiles.get(&p)) {
        if let Some(m) = p.muzzle_flash_model.as_deref().filter(|m| !m.trim().is_empty()) {
            match weapon_model_with(out, m, true) {
                Ok(name) => {
                    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
                    let t = out.vfs.read(&path).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["ProjectileNode", "##ProjectileNode"]));
                    let (r, tr, sc) = t.map_or(([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], [0.0; 3], 1.0), |t| (t.rotation, t.translation, t.scale));
                    let dur = if p.muzzle_flash_duration > 0.0 { p.muzzle_flash_duration } else { 0.05 };
                    text += &format!(
                        "muzzle {name} {dur:.3} {} {} {sc}\n",
                        r.iter().map(|v| format!("{v:.5}")).collect::<Vec<_>>().join(" "),
                        tr.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" ")
                    );
                }
                Err(e) => eprintln!("muzzle flash {m}: {e}"),
            }
        }
    }
    // Each material's impact (IPDS -> IPCT): the texture of its effect model ("-" without
    // one) and its sound (IPCT SNAM, else NAM1), `impact_sound <mat> <min> <max> <files>`
    // [NVForever fx.rs Impact, audio.md §11.1].
    if let Some(set) = w.impact_dataset {
        let mut cache = HashMap::new();
        for mat in fnv_combat::fx::IMPACT_MATERIALS {
            let Some(imp) = fx.impact(set, mat) else { continue };
            let tex = imp.model.as_deref().and_then(|model| {
                let path = format!("meshes\\{}", model.to_ascii_lowercase().replace('/', "\\"));
                let tex = out.vfs.read(&path).and_then(|b| first_texture(&b))?;
                out.texture(&tex)
            });
            text += &format!("impact {mat} {} {:.2}\n", tex.as_deref().unwrap_or("-"), if imp.effect_duration > 0.0 { imp.effect_duration } else { 0.5 });
            if let Some(s) = imp.sound_1.or(imp.sound_2) {
                if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                    if files.split(' ').nth(2).is_some_and(|f| !f.is_empty()) {
                        text += &format!("impact_sound {mat} {files}\n");
                    }
                }
            }
        }
    }
    text
}
