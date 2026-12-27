//! Sample NVForever's decoded NIF emitters for the Vita's bounded billboard player.
use fnv_nif::anim::{self, BoolTrack, Keys, ValueTrack};
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, Transform};
use fnv_nif::value::{Struct, Value};
use fnv_nif::NifFile;
use glam::{Affine3A, Mat3, Vec3};
use nvv_cooked::blastfx::{Catalog, Emitter, Frame, Shape, FILE, MAX_EMISSION_SECONDS, SAMPLE_HZ, TEXTURES};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub fn cook(forms: &fnv_combat::CombatForms, lights: std::collections::BTreeMap<u32, [f32; 4]>, addons: &Addons, schema: &fnv_nif::schema::Schema, vfs: &mut nvv_cook::Vfs, out: &Path) -> Result<(), String> {
    let mut effects = Catalog { lights, ..Default::default() };
    let mut models = HashMap::<String, Option<usize>>::new();
    let mut saved = HashMap::<String, Option<String>>::new();
    let mut missing = Vec::new();
    let mut unsupported = BTreeSet::new();
    std::fs::create_dir_all(out.join(TEXTURES)).map_err(|e| e.to_string())?;
    let mut explosions: Vec<_> = forms.explosions.iter().collect();
    explosions.sort_by_key(|(id, _)| **id);
    let mut with_model = 0;
    for (id, explosion) in explosions {
        let Some(model) = &explosion.model else { continue };
        with_model += 1;
        let model = model.replace('/', "\\").to_ascii_lowercase();
        let path = if model.starts_with("meshes\\") { model } else { format!("meshes\\{model}") };
        if path.ends_with("\\fxnullexplosionart.nif") {
            effects.explosions.insert(id.0, None);
            continue;
        }
        let index = *models.entry(path.clone()).or_insert_with(|| {
            let bytes = vfs.read(&path)?;
            let trace = std::env::var("NVV_BLAST_TRACE").is_ok_and(|query| path.contains(&query));
            if trace { eprintln!("{path}: {} bytes", bytes.len()); }
            let emitters: Vec<_> = whole(&bytes, addons, vfs, schema, &mut unsupported, trace, false).into_iter().filter_map(|mut emitter| {
                emitter.texture = save_texture(&mut saved, vfs, out, &emitter.texture)?;
                Some(emitter)
            }).collect();
            if emitters.is_empty() { return None; }
            let index = effects.models.len();
            effects.models.push(emitters);
            Some(index)
        });
        if let Some(index) = index {
            effects.explosions.insert(id.0, Some(index));
        } else {
            missing.push((id.0, path));
        }
    }
    let path = out.join(FILE);
    let file = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    effects.write(file).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("Explosion FX: {} of {with_model} modelled records with sprites, {} intentionally invisible, {} unique NIFs with sprites, {} emitters, {} textures",
        effects.explosions.values().filter(|e| e.is_some()).count(), effects.explosions.values().filter(|e| e.is_none()).count(),
        effects.models.len(), effects.models.iter().map(Vec::len).sum::<usize>(), saved.values().filter(|x| x.is_some()).count());
    println!("Fallback records: {missing:?}");
    println!("Unmodelled particle modifiers: {unsupported:?}");
    Ok(())
}

/// `--impact-fx`: the particle systems of what shots strike, by impact data set and material
/// (IPDS, IPCT), and their textures in one file.
pub fn cook_impacts(fx: &fnv_combat::fx::FxForms, addons: &Addons, schema: &fnv_nif::schema::Schema, vfs: &mut nvv_cook::Vfs, out: &Path) -> Result<String, String> {
    use nvv_cooked::blastfx::{Burst, ImpactCatalog, IMPACT_FILE, IMPACT_PACK};
    let mut set = ImpactCatalog::default();
    let mut models = HashMap::<String, Option<usize>>::new();
    let mut unsupported = BTreeSet::new();
    let mut without = BTreeSet::new();
    let mut pack = Vec::new();
    set.weapons = fx.weapons.iter().filter_map(|(id, w)| Some((id.0, w.impact_dataset?.0))).collect();
    for id in set.weapons.values().copied().collect::<BTreeSet<_>>() {
        for material in fnv_combat::fx::IMPACT_MATERIALS {
            let Some(impact) = fx.impact(fnv_sim::FormId(id), material) else { continue };
            let Some(model) = &impact.model else { continue };
            let path = format!("meshes\\{}", model.to_ascii_lowercase().replace('/', "\\").trim_start_matches("meshes\\"));
            let index = *models.entry(path.clone()).or_insert_with(|| {
                let trace = std::env::var("NVV_BLAST_TRACE").is_ok_and(|q| path.contains(&q));
                let bytes = vfs.read(&path)?;
                let mut all = whole(&bytes, addons, vfs, schema, &mut unsupported, trace, false);
                all.extend(flashes(&bytes, schema, impact.effect_duration, trace));
                let emitters: Vec<_> = all.into_iter().filter_map(|mut e| {
                    let name = nvv_cook::hash_name(&e.texture);
                    if !set.textures.iter().any(|t| t.0 == name) {
                        let bytes = fx_texture(vfs, &e.texture, 128)?;
                        set.textures.push((name.clone(), pack.len() as u32, bytes.len() as u32));
                        pack.extend(bytes);
                    }
                    e.texture = name;
                    Some(e)
                }).collect();
                if emitters.is_empty() { return None; }
                set.models.push(emitters);
                Some(set.models.len() - 1)
            });
            let Some(model) = index else { without.insert(path); continue };
            let way = match impact.orientation.as_deref() { Some("Projectile Vector") => 1, Some("Projectile Reflection") => 2, _ => 0 };
            set.sets.entry(id).or_default().insert(material.to_string(), Burst { model, way });
        }
    }
    std::fs::create_dir_all(out.join("combat")).map_err(|e| e.to_string())?;
    std::fs::write(out.join(IMPACT_PACK), &pack).map_err(|e| e.to_string())?;
    set.write(std::fs::File::create(out.join(IMPACT_FILE)).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(format!("impact particles: {} weapons, {} sets, {} models, {} emitters, {} textures ({} KiB); models with none: {without:?}; modifiers left out: {unsupported:?}",
        set.weapons.len(), set.sets.len(), set.models.len(), set.models.iter().map(Vec::len).sum::<usize>(), set.textures.len(), pack.len() / 1024))
}

/// `--placed-fx`: the particle systems of every placed object's model (fires, smoke, steam,
/// dust devils), for the Vita to play around the player.
#[allow(clippy::too_many_arguments)]
pub fn cook_placed(lo: &fnv_esm::LoadOrder, esm: &fnv_esm::Schema, ix: &fnv_world::WorldIndex, forms: &fnv_sim::FormStore, interiors: &std::collections::HashSet<u32>, worlds: &[u32], schema: &fnv_nif::schema::Schema, vfs: &mut nvv_cook::Vfs, out: &Path) -> Result<String, String> {
    use nvv_cooked::blastfx::{PlacedCatalog, PlacedSystems, PLACED_FILE};
    let mut set = PlacedCatalog::default();
    let addons = addons(lo);
    let mut models = HashMap::<String, Option<usize>>::new();
    let mut saved = HashMap::<String, Option<String>>::new();
    let mut unsupported = BTreeSet::new();
    std::fs::create_dir_all(out.join(TEXTURES)).map_err(|e| e.to_string())?;
    // An object that moves draws the whole of its model itself.
    let moving = std::fs::read_to_string(out.join(nvv_cooked::actors::ACTOR_DIR).join("objects.txt")).map(|t| nvv_cooked::objects::Objects::refs(&t)).map_err(|e| format!("objects.txt (cook --objects first): {e}"))?;
    let mut carded = HashMap::<String, Option<usize>>::new();
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let (place, interior) = match c.world {
            Some(w) if worlds.contains(&w) => (w, false),
            None if interiors.contains(&cell) => (cell, true),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, esm, r) else { continue };
        let Some(base) = p.base else { continue };
        if p.deleted() || p.primitive { continue; }
        let Some(sig) = forms.sig(fnv_sim::FormId(base)) else { continue };
        let Some(path) = crate::loose::model_path(lo, base, sig) else { continue };
        let path = format!("meshes\\{}", path.to_ascii_lowercase().replace('/', "\\").trim_start_matches("meshes\\"));
        let model = *models.entry(path.clone()).or_insert_with(|| {
            // Most models have none: their bytes tell without a parse.
            let bytes = vfs.read(&path).filter(|b| b.windows(14).any(|w| w == b"ParticleSystem") || b.windows(11).any(|w| w == b"BSValueNode"))?;
            let emitters: Vec<_> = whole(&bytes, &addons, vfs, schema, &mut unsupported, false, true).into_iter().filter_map(|mut e| {
                e.texture = save_texture(&mut saved, vfs, out, &e.texture)?;
                Some(e)
            }).collect();
            if emitters.is_empty() { return None; }
            set.models.push(emitters);
            Some(set.models.len() - 1)
        });
        let cards = carded.entry(path.clone()).or_insert_with(|| {
            let cards: Vec<_> = nvv_mesh::cards::cards(&vfs.read(&path)?, schema).ok()?.into_iter().filter_map(|c| {
                let texture = save_texture(&mut saved, vfs, out, &c.texture)?;
                Some(nvv_cooked::blastfx::Card { at: c.at, size: c.size, uv: c.uv, texture, blend: c.blend, color: c.color, lit: c.lit })
            }).collect();
            if cards.is_empty() { return None; }
            println!("glow cards: {path}: {cards:?}");
            set.cards.push(cards);
            Some(set.cards.len() - 1)
        }).filter(|_| !moving.contains(&r));
        if model.is_none() && cards.is_none() { continue; }
        // Rx(-x) Ry(-y) Rz(-z), as everything placed (`nvv_render::placement_matrix`).
        let [x, y, z] = p.rotation;
        let turn = Mat3::from_rotation_x(-x) * Mat3::from_rotation_y(-y) * Mat3::from_rotation_z(-z);
        let at = |model| PlacedSystems { form: r, place, interior, at: p.position, scale: p.scale, model, off: p.flags & 0x800 != 0, follows: p.enable_parent,
            axis: turn.to_cols_array_2d() };
        set.places.extend(model.map(at));
        set.card_places.extend(cards.map(at));
    }
    let path = out.join(PLACED_FILE);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    set.write(std::fs::File::create(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(format!("glow cards: {} references of {} models; placed particles: {} references, {} of {} models, {} emitters, {} textures; modifiers left out: {unsupported:?}",
        set.card_places.len(), set.cards.len(), set.places.len(), set.models.len(), models.len(), set.models.iter().map(Vec::len).sum::<usize>(), saved.values().flatten().count()))
}

/// An effect texture for the Vita, at most 256 texels wide; its cooked name.
fn save_texture(saved: &mut HashMap<String, Option<String>>, vfs: &mut nvv_cook::Vfs, out: &Path, key: &str) -> Option<String> {
    saved.entry(key.to_string()).or_insert_with(|| {
        let bytes = fx_texture(vfs, key, 256)?;
        let name = nvv_cook::hash_name(key);
        std::fs::write(out.join(TEXTURES).join(&name), bytes).ok()?;
        Some(name)
    }).clone()
}

/// The texture `key`, at most `most` texels wide.
fn fx_texture(vfs: &mut nvv_cook::Vfs, key: &str, most: u32) -> Option<Vec<u8>> {
    let bytes = vfs.read(key)?;
    let header = fnv_dds::DdsHeader::parse(&bytes).ok()?;
    // Cap large textures but leave small flipbooks intact.
    let size = header.level_dims(0);
    let mip = (0..5).find(|&i| header.level_dims(i).0.max(header.level_dims(i).1) <= most).unwrap_or(4);
    if size.0.max(size.1) <= most { Some(bytes) } else { nvv_cook::strip_mips(&bytes, mip) }
}

fn finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > -1e30 { v } else { fallback }
}

fn float(s: &Struct, name: &str, fallback: f32) -> f32 {
    finite(s.float(name).unwrap_or(fallback), fallback)
}

fn affine(t: &Transform) -> Affine3A {
    Affine3A::from_mat3_translation(Mat3::from_cols_array(&t.rotation).transpose() * t.scale, t.translation.into())
}

/// The light each explosion sets where it goes off (EXPL DATA's LIGH, placed by
/// Explosion::Initialize @fnv 0x009acd60, explosion.cpp): its radius, its colour by its fade.
pub fn lights(lo: &fnv_esm::LoadOrder, fx: &fnv_combat::fx::FxForms) -> BTreeMap<u32, [f32; 4]> {
    let mut of = HashMap::new();
    for (id, d) in lo.index.iter().filter_map(|(id, v)| Some((id, v.last()?))) {
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"LIGH" { continue; }
        let Ok(subs) = r.subrecords() else { continue };
        let sub = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).map(|s| s.data.to_vec());
        let fade = sub(b"FNAM").and_then(|f| f.get(..4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))).unwrap_or(1.0);
        if let Some(l) = sub(b"DATA").and_then(|d| light(&d, fade)) {
            of.insert(*id, l);
        }
    }
    fx.explosions.iter().filter_map(|(id, e)| Some((id.0, *of.get(&e.light?.0)?))).collect()
}

/// LIGH DATA: the radius at 4, the colour at 8 (bytes); FNAM the fade.
fn light(data: &[u8], fade: f32) -> Option<[f32; 4]> {
    let radius = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) as f32;
    let c = data.get(8..11)?;
    (radius > 0.0 && fade.is_finite() && fade > 0.0).then(|| [radius, c[0] as f32 / 255.0 * fade, c[1] as f32 / 255.0 * fade, c[2] as f32 / 255.0 * fade])
}

/// The models of the add-on nodes (ADDN) by their number.
pub type Addons = HashMap<i64, String>;

pub fn addons(lo: &fnv_esm::LoadOrder) -> Addons {
    let mut out = Addons::new();
    for d in lo.index.values().filter_map(|v| v.last()) {
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"ADDN" { continue; }
        let Ok(subs) = r.subrecords() else { continue };
        let of = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).map(|s| s.data.to_vec());
        let (Some(number), Some(model)) = (of(b"DATA"), of(b"MODL")) else { continue };
        let Some(number) = number.get(..4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]])) else { continue };
        let model = String::from_utf8_lossy(&model).trim_end_matches('\0').to_ascii_lowercase().replace('/', "\\");
        out.insert(number as i64, format!("meshes\\{}", model.trim_start_matches("meshes\\")));
    }
    out
}

/// The emitters of a model and of the add-on nodes in it: a `BSValueNode` names an ADDN record,
/// whose own model's particles are made where the node is (the game's dirt, sparks, blood,
/// smoke and small fires are all such), in the world and not in the model.
fn whole(bytes: &[u8], addons: &Addons, vfs: &mut nvv_cook::Vfs, schema: &fnv_nif::schema::Schema, unsupported: &mut BTreeSet<String>, trace: bool, placed: bool) -> Vec<Emitter> {
    let mut out = parse(bytes, schema, unsupported, trace, placed);
    let Ok(file) = NifFile::parse(bytes, Some(schema)) else { return out };
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<_, _> = objects.iter().map(|o| (o.block, o)).collect();
    for (i, b) in file.blocks.iter().enumerate() {
        if b.type_name != "BSValueNode" { continue; }
        let Some(path) = dec.get(i as i32).and_then(|s| addons.get(&s.int("value")?)) else { continue };
        let mut at = Affine3A::IDENTITY;
        let mut node = by_block.get(&i);
        for _ in 0..128 {
            // (The root's own place is the reference's.)
            let Some(o) = node.filter(|o| o.parent.is_some()) else { break };
            at = affine(&o.transform) * at;
            node = o.parent.and_then(|p| by_block.get(&p));
        }
        let Some(bytes) = vfs.read(path) else { continue };
        if trace { eprintln!("  add-on {path} at {:?}", at.translation); }
        let k = at.transform_vector3(Vec3::X).length();
        for mut e in parse(&bytes, schema, unsupported, trace, placed) {
            for f in &mut e.frames {
                f.offset = at.transform_point3(f.offset.into()).to_array();
                f.axis = f.axis.map(|a| at.transform_vector3(a.into()).normalize_or(a.into()).to_array());
                f.speed *= k;
                f.radius *= k;
            }
            e.points.iter_mut().for_each(|p| *p = at.transform_vector3((*p).into()).to_array());
            e.volume = e.volume.map(|v| v * k);
            e.variation[0] *= k;
            e.variation[1] *= k;
            e.upright = true;
            out.push(e);
        }
    }
    out
}

/// The small shapes of an impact's model that swell and fade (a flash, a jet, a splash), each
/// with its triangles, its colours and its way over its life.
fn flashes(bytes: &[u8], schema: &fnv_nif::schema::Schema, lasts: f32, trace: bool) -> Vec<Emitter> {
    const SAMPLES: usize = 24;
    let Ok(file) = NifFile::parse(bytes, Some(schema)) else { return Vec::new() };
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<_, _> = objects.iter().map(|o| (o.block, o)).collect();
    let type_of = |i: i32| file.blocks.get(i as usize).map_or("", |b| b.type_name.as_str());
    // A block's own controllers, with their interpolators.
    let controllers = |block: i32| {
        let mut out = Vec::new();
        let mut c = dec.get(block).and_then(|s| s.block_ref("controller")).unwrap_or(-1);
        while let Some(s) = dec.get(c).filter(|_| out.len() < 16) {
            out.push((type_of(c), s.block_ref("interpolator").unwrap_or(-1), float(s, "stop_time", 0.0)));
            c = s.block_ref("next_controller").unwrap_or(-1);
        }
        out
    };
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| fnv_nif::scene::SHAPE_TYPES.contains(&o.type_name.as_str())) {
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let props = shape.refs("properties").unwrap_or_default();
        if !props.iter().any(|&p| type_of(p) == "BSShaderNoLightingProperty") { continue; }
        let Some(texture) = props.iter().find_map(|&p| dec.get(p)?.text("file_name").and_then(nvv_mesh::normalize_texture)) else { continue };
        let Some(flags) = props.iter().find(|&&p| type_of(p) == "NiAlphaProperty").and_then(|&p| dec.get(p)?.int("flags")).filter(|f| f & 1 != 0) else { continue };
        let Some(mesh) = shape.block_ref("data").and_then(|d| dec.get(d)).map(mesh_data).filter(|m| m.positions.len() >= 3) else { continue };
        let material = props.iter().find(|&&p| type_of(p) == "NiMaterialProperty").copied().unwrap_or(-1);
        let fade = controllers(material).into_iter().find(|c| c.0 == "NiAlphaController");
        let alpha = dec.get(material).map_or(1.0, |m| float(m, "alpha", 1.0));
        let glow = dec.get(material).and_then(|m| m.floats("emissive_color")).and_then(|c| <[f32; 3]>::try_from(c).ok()).unwrap_or([1.0; 3]);
        let most = glow.iter().copied().fold(0.0, f32::max);
        let tint = if most > 0.0 { glow.map(|c| (c / most).clamp(0.0, 1.0)) } else { [1.0; 3] };
        // Its nodes from itself up to the root, or to one that turns to the camera, each with its track.
        let mut chain = Vec::new();
        let mut above = Affine3A::IDENTITY;
        let mut turns = false;
        let mut up: Option<Vec3> = None;
        let mut node = Some(o);
        while let Some(n) = node.filter(|_| chain.len() < 32) {
            if turns {
                let n = affine(&n.transform);
                above = n * above;
                up = up.map(|u| n.transform_vector3(u));
            } else {
                turns = n.type_name == "NiBillboardNode";
                let moves = controllers(n.block as i32).into_iter().find(|c| c.0 == "NiTransformController");
                chain.push((n.transform.clone(), moves.and_then(|c| anim::transform_track(&dec, c.1, type_of(c.1))), moves.map_or(0.0, |c| c.2)));
                if turns {
                    let own = affine(&n.transform);
                    let mode = dec.get(n.block as i32).and_then(|s| s.int("billboard_mode")).unwrap_or(0);
                    up = matches!(mode, 1 | 5 | 9).then(|| own.transform_vector3(Vec3::Y));
                    above = Affine3A::from_scale_rotation_translation(Vec3::splat(own.transform_vector3(Vec3::X).length()), glam::Quat::IDENTITY, own.translation.into());
                    chain.last_mut().unwrap().0 = Transform { rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.], translation: [0.0; 3], scale: 1.0 };
                }
            }
            node = n.parent.and_then(|p| by_block.get(&p)).copied();
        }
        let ends = chain.iter().map(|c| c.2).fold(fade.map_or(0.0, |f| f.2), f32::max);
        let life = if ends > 0.0 && lasts > 0.0 { ends.min(lasts) } else { ends.max(lasts) }.clamp(0.05, 4.0);
        let at = |t: f32| {
            let mut m = Affine3A::IDENTITY;
            for (own, track, _) in &chain {
                let (scale, turn, place) = affine(own).to_scale_rotation_translation();
                let (mut scale, mut turn, mut place) = (scale.x, turn, place);
                if let Some(k) = track {
                    if let Some([s]) = k.scale.sample(t).filter(|s| s[0].is_finite()) { scale = s; }
                    if let Some([w, x, y, z]) = k.rotation_at(t) { turn = glam::Quat::from_xyzw(x, y, z, w); }
                    if let Some(p) = k.translation.sample(t).filter(|p| p.iter().all(|v| v.is_finite())) { place = p.into(); }
                }
                m = Affine3A::from_scale_rotation_translation(Vec3::splat(scale), turn, place) * m;
            }
            m
        };
        let times: Vec<f32> = (0..=SAMPLES).map(|i| life * i as f32 / SAMPLES as f32).collect();
        let grown = Affine3A::from_scale(Vec3::splat(above.transform_vector3(Vec3::X).length()));
        let poses: Vec<[f32; 12]> = times.iter().map(|&t| if turns { grown * at(t) } else { at(t) }.to_cols_array()).collect();
        if !poses.iter().flatten().all(|v| v.is_finite()) || mesh.triangles.len() > Shape::MOST { continue; }
        let corners: Vec<_> = mesh.triangles.iter().flatten().filter_map(|&i| {
            let i = i as usize;
            Some((*mesh.positions.get(i)?, mesh.uv_sets.first().and_then(|s| s.get(i)).copied().unwrap_or_default(), mesh.colors.get(i).copied().unwrap_or([1.0; 4])))
        }).collect();
        if corners.is_empty() || corners.len() % 3 != 0 { continue; }
        let color = times.iter().map(|&t| {
            let a = fade.and_then(|f| match anim::value_track(&dec, f.1, type_of(f.1)) { Some(ValueTrack::Float(k)) => k.sample(t), _ => None }).map_or(alpha, |[a]| a);
            [tint[0], tint[1], tint[2], finite(a, 0.0).clamp(0.0, 1.0)]
        }).collect();
        if trace { eprintln!("  flash {:?}: {} triangles, {life} s, to the camera {turns} about {up:?}, {texture}, from {:?} to {:?}", o.name, corners.len() / 3, poses[0], poses[SAMPLES]); }
        out.push(Emitter {
            texture, blend: [((flags >> 1) & 15) as u8, ((flags >> 5) & 15) as u8], max: 1, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0; 5], spin: [0.0; 4], spin_random_sign: false, gravity: [0.0; 3], drag: 0.0, grow_fade: [0.0, 0.0, 1.0],
            color, uv: Vec::new(), lit: false, upright: false,
            mesh: Some(Shape { corners, poses, faces: turns.then(|| above.translation.to_array()), up: up.map(|u| u.normalize_or(Vec3::Z).to_array()) }),
            frames: vec![Frame { rate: SAMPLE_HZ, offset: [0.0; 3], axis: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], speed: 0.0,
                radius: 1.0, life, declination: 0.0, planar_angle: 0.0 }],
        });
    }
    out
}

/// The emitters of a model. `placed`: it stands in the world and its effect goes round (its
/// Idle sequence's, else SpecialIdle's, else the first's that drives it, as NVForever
/// particles.rs `sequence_emitter`), else it is played once.
fn parse(bytes: &[u8], schema: &fnv_nif::schema::Schema, unsupported: &mut BTreeSet<String>, trace: bool, placed: bool) -> Vec<Emitter> {
    let Ok(file) = NifFile::parse(bytes, Some(schema)) else { return Vec::new() };
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<_, _> = objects.iter().map(|o| (o.block, o)).collect();
    let type_of = |i: i32| file.blocks.get(i as usize).map_or("", |b| b.type_name.as_str());
    let place = |block: i32| {
        let mut out = Affine3A::IDENTITY;
        let mut node = by_block.get(&(block as usize));
        for _ in 0..128 {
            let Some(o) = node.filter(|o| o.parent.is_some()) else { break };
            out = affine(&o.transform) * out;
            node = o.parent.and_then(|p| by_block.get(&p));
        }
        out
    };
    let mut out = Vec::new();
    for (i, b) in file.blocks.iter().enumerate() {
        if !matches!(b.type_name.as_str(), "NiParticleSystem" | "BSStripParticleSystem") { continue; }
        let Ok(ps) = &dec.blocks[i] else { continue };
        let Some(data) = ps.block_ref("data").and_then(|r| dec.get(r)) else { continue };
        let max = data.int("bs_max_vertices").unwrap_or(0).clamp(0, 96) as u16;
        if trace { eprintln!("  {}: capacity {max}; props {:?}; modifiers {:?}", ps.text("name").unwrap_or("?"), ps.refs("properties"), ps.refs("modifiers").unwrap_or_default().iter().map(|&r| type_of(r)).collect::<Vec<_>>()); }
        if max == 0 { continue; }
        let parent = objects.iter().find(|o| o.is_node && o.children.contains(&i)).map_or(-1, |o| o.block as i32);
        let k = float(ps, "scale", 1.0).abs() * place(parent).transform_vector3(Vec3::X).length();
        let mut props = Vec::new();
        let mut node = Some(i);
        for _ in 0..128 {
            let Some(j) = node else { break };
            if let Some(s) = dec.get(j as i32) {
                props.extend(s.refs("properties").unwrap_or_default());
                props.extend(s.block_ref("shader_property"));
                props.extend(s.block_ref("alpha_property"));
            }
            node = if j == i { usize::try_from(parent).ok() } else { by_block.get(&j).and_then(|o| o.parent) };
        }
        let texture = props.iter().filter_map(|&p| {
            let s = dec.get(p)?;
            let direct = s.text("file_name");
            let legacy = s.strukt("base_texture").and_then(|b| dec.get(b.block_ref("source")?)).and_then(|t| t.text("file_name"));
            let atlas = s.block_ref("texture_set").and_then(|r| dec.get(r)).and_then(|v| v.list("textures")).and_then(|a| a.first())
                .and_then(|v| match v { Value::Str { text, .. } => text.as_deref(), _ => None });
            direct.or(legacy).or(atlas).and_then(nvv_mesh::normalize_texture)
        }).next();
        if trace { eprintln!("    material {texture:?}; property types {:?}", props.iter().map(|&r| type_of(r)).collect::<Vec<_>>()); }
        let Some(texture) = texture else { continue };
        let blend = props.iter().find(|&&r| type_of(r) == "NiAlphaProperty").and_then(|&r| dec.get(r)?.int("flags"))
            .filter(|flags| flags & 1 != 0).map_or([6, 7], |f| [((f >> 1) & 15) as u8, ((f >> 5) & 15) as u8]);
        let uv: Vec<[f32; 4]> = data.floats("subtexture_offsets").unwrap_or_default().chunks_exact(4)
            .filter(|r| r.iter().all(|v| v.is_finite()) && r[1] > 0.0 && r[3] > 0.0)
            .map(|r| [r[0], r[2], r[0] + r[1], r[2] + r[3]]).collect();
        let lit = props.iter().any(|&r| type_of(r) == "BSShaderPPLightingProperty");
        // The material's alpha scales the texel's; at 0 the original shows nothing
        // (@fnv 0x00bc6fe0, see `nvv_mesh::transparent_unlit`).
        let material = props.iter().find(|&&r| type_of(r) == "NiMaterialProperty").and_then(|&r| dec.get(r)).map_or(1.0, |m| float(m, "alpha", 1.0)).clamp(0.0, 1.0);
        if placed && material <= 0.0 { continue; }
        let modifiers = ps.refs("modifiers").unwrap_or_default();
        for &em in modifiers {
            let shape = match type_of(em) {
                "NiPSysBoxEmitter" => 1, "NiPSysSphereEmitter" => 2, "NiPSysCylinderEmitter" => 3,
                "NiPSysMeshEmitter" => 4, _ => continue,
            };
            let Some(emitter) = dec.get(em) else { continue };
            let emitter_name = emitter.text("name").unwrap_or_default();
            let origin = emitter.block_ref("emitter_object").unwrap_or(parent);
            let m = place(origin);
            let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|d| m.transform_vector3(d).normalize_or(d).to_array());
            let f = |s, d| float(emitter, s, d);
            let r = f("radius", 0.0);
            let volume = if shape == 1 { [f("width", 0.0), f("height", 0.0), f("depth", 0.0)] } else { [r, r, f("height", 0.0)] };
            let points = if shape == 4 {
                let mut points = Vec::new();
                for &g in emitter.refs("emitter_meshes").unwrap_or_default() {
                    let Some(geom) = dec.get(g).and_then(|s| dec.get(s.block_ref("data")?)) else { continue };
                    let md = mesh_data(geom);
                    for p in md.positions.iter().step_by((md.positions.len() / 64).max(1)).take(64) {
                        points.push((place(g).transform_point3((*p).into()) - Vec3::from(m.translation)).to_array());
                    }
                }
                points
            } else {
                Vec::new()
            };
            let mut rate = None;
            let mut active: Option<BoolTrack> = None;
            let mut tracks = BTreeMap::new();
            let mut start = 0.0;
            let mut cycle = 0;
            let mut stop = 0.0f32;
            let track = |idx: i32| match anim::value_track(&dec, idx, type_of(idx)) {
                Some(ValueTrack::Float(track)) => Some(track),
                _ => None,
            };
            let mut c = ps.block_ref("controller").unwrap_or(-1);
            for _ in 0..64 {
                let Some(ctl) = dec.get(c) else { break };
                let kind = type_of(c);
                let name_matches = ctl.text("modifier_name").is_none_or(|name| name == emitter_name);
                if name_matches && matches!(kind, "NiPSysEmitterCtlr" | "BSPSysMultiTargetEmitterCtlr") {
                    rate = ctl.block_ref("interpolator").and_then(track).or(rate);
                    active = ctl.block_ref("visibility_interpolator").and_then(|r| anim::bool_track(&dec, r)).or(active);
                    start = float(ctl, "start_time", 0.0);
                    stop = float(ctl, "stop_time", stop);
                    cycle = (ctl.int("flags").unwrap_or(0) >> 1) & 3;
                } else if name_matches && kind.starts_with("NiPSysEmitter") {
                    if let Some(t) = ctl.block_ref("interpolator").and_then(track) { tracks.insert(kind, t); }
                }
                c = ctl.block_ref("next_controller").unwrap_or(-1);
            }
            // Explosions play the model's first effect sequence. Use its linked
            // interpolators when the system's controller is a blend placeholder.
            let mut sequences: Vec<usize> = file.blocks.iter().enumerate().filter(|(_, b)| b.type_name == "NiControllerSequence").map(|(j, _)| j).collect();
            if placed {
                sequences.sort_by_key(|&j| match dec.get(j as i32).and_then(|s| s.text("name")).unwrap_or_default().to_ascii_lowercase().as_str() {
                    "idle" => 0,
                    "specialidle" => 1,
                    _ => 2,
                });
            }
            for j in sequences {
                let Some(s) = dec.get(j as i32) else { continue };
                let mut drives = false;
                for cb in s.list("controlled_blocks").unwrap_or_default() {
                    let Value::Struct(cb) = cb else { continue };
                    if cb.text("node_name") != ps.text("name") { continue; }
                    let kind = cb.text("controller_type").unwrap_or_default();
                    let interp = cb.block_ref("interpolator").unwrap_or(-1);
                    if kind == "NiPSysEmitterCtlr" {
                        match cb.text("interpolator_id") {
                            Some("BirthRate") => { rate = track(interp).or(rate); drives = true; }
                            Some("EmitterActive") => { active = anim::bool_track(&dec, interp).or(active); drives = true; }
                            _ => {}
                        }
                    } else if kind.starts_with("NiPSysEmitter") && cb.text("controller_id") == Some(emitter_name) {
                        if let Some(t) = track(interp) { tracks.insert(kind, t); }
                    }
                }
                if drives {
                    start = float(s, "start_time", 0.0);
                    stop = float(s, "stop_time", stop);
                    cycle = s.int("cycle_type").unwrap_or(0);
                    break;
                }
            }
            let Some(rate) = rate else { continue };
            let stored_on = !matches!(emitter.get("active"), Some(Value::Bool(false)));
            if stop <= start { stop = start + 0.35; }
            let n = ((stop - start).clamp(1.0 / SAMPLE_HZ, MAX_EMISSION_SECONDS) * SAMPLE_HZ).ceil() as usize;
            let mut frames = Vec::with_capacity(n);
            for i in 0..n {
                let from = start + i as f32 / SAMPLE_HZ;
                let to = (start + (i + 1) as f32 / SAMPLE_HZ).min(stop);
                let t = (from + to) * 0.5;
                let at = |controller, field, default| tracks.get(controller).and_then(|k| k.sample(t)).map_or_else(|| f(field, default), |[v]| finite(v, f(field, default)));
                // Vanilla's frag explosion is on for 10 microseconds at a very high
                // birth rate. Integrate the controller's on intervals before resampling.
                let hz = interval_births(active.as_ref(), stored_on, from, to, |t| {
                    rate.sample(t).map_or(0.0, |[v]| finite(v, 0.0)).max(0.0)
                }) * SAMPLE_HZ;
                frames.push(Frame { rate: hz, offset: m.translation.into(), axis: axes,
                    speed: k * at("NiPSysEmitterSpeedCtlr", "speed", 0.0),
                    radius: k * at("NiPSysEmitterInitialRadiusCtlr", "initial_radius", 1.0),
                    life: at("NiPSysEmitterLifeSpanCtlr", "life_span", 1.0),
                    declination: at("NiPSysEmitterDeclinationCtlr", "declination", 0.0),
                    planar_angle: at("NiPSysEmitterPlanarAngleCtlr", "planar_angle", 0.0) });
            }
            if placed {
                let same = |a: &Frame, b: &Frame| [a.rate - b.rate, a.speed - b.speed, a.radius - b.radius, a.life - b.life, a.declination - b.declination, a.planar_angle - b.planar_angle].iter().all(|d| d.abs() < 1e-3);
                // What ends (cycle 2) goes on as its end is; what never changes needs one frame.
                let end = frames.len() - 1;
                if cycle == 2 || frames.iter().all(|f| same(f, &frames[end])) { frames.drain(..end); }
                if frames.iter().all(|f| f.rate <= 0.0) { frames.clear(); }
            } else {
                frames.truncate(frames.iter().rposition(|f| f.rate > 0.0).map_or(0, |n| n+1));
            }
            if trace { eprintln!("    {emitter_name}: {start}..{stop}, stored={stored_on}, active={active:?}, emitted frames {}", frames.len()); }
            if frames.is_empty() { continue; }
            let initial = rgba(emitter, "initial_color", [1.0; 4]);
            let mut out_emitter = Emitter {
                texture: texture.clone(), blend, max, shape, volume: volume.map(|x| x * k), points,
                variation: [f("speed_variation", 0.0) * k, f("radius_variation", 0.0) * k, f("life_span_variation", 0.0), f("declination_variation", 0.0), f("planar_angle_variation", 0.0)],
                spin: [0.0; 4], spin_random_sign: false, gravity: [0.0; 3], drag: 0.0, grow_fade: [0.0, 0.0, 1.0],
                color: vec![[1.0; 4]], uv: uv.clone(), frames, lit, upright: false, mesh: None,
            };
            for &r in modifiers {
                let Some(s) = dec.get(r) else { continue };
                if matches!(s.get("active"), Some(Value::Bool(false))) { continue; }
                let f = |key, d| float(s, key, d);
                match type_of(r) {
                    "NiPSysGrowFadeModifier" => out_emitter.grow_fade = [f("grow_time", 0.0), f("fade_time", 0.0), f("base_scale", 1.0)],
                    "NiPSysRotationModifier" => {
                        out_emitter.spin = [f("rotation_angle", 0.0), f("rotation_angle_variation", 0.0), f("rotation_speed", 0.0), f("rotation_speed_variation", 0.0)];
                        out_emitter.spin_random_sign = matches!(s.get("random_rot_speed_sign"), Some(Value::Bool(true)));
                    }
                    "NiPSysGravityModifier" if s.int("force_type").unwrap_or(0) == 0 => {
                        let axis = s.floats("gravity_axis").and_then(|v| <[f32; 3]>::try_from(v).ok()).unwrap_or([0.0, 0.0, -1.0]);
                        let force = place(s.block_ref("gravity_object").unwrap_or(-1)).transform_vector3(axis.into()).normalize_or_zero() * k * f("strength", 0.0);
                        out_emitter.gravity = (Vec3::from(out_emitter.gravity) + force).to_array();
                    }
                    "NiPSysDragModifier" => out_emitter.drag = (out_emitter.drag + f("percentage", 0.0)).clamp(0.0, 1.0),
                    "NiPSysColorModifier" => {
                        if let Some(keys) = s.block_ref("data").and_then(|d| dec.get(d)).and_then(|d| d.strukt("data")).and_then(Keys::<4>::from_group) {
                            out_emitter.color = (0..=24).map(|i| keys.sample(i as f32 / 24.0).unwrap_or([1.0; 4])).collect();
                        }
                    }
                    "BSPSysSimpleColorModifier" => {
                        if let Some(colors) = s.floats("colors").filter(|c| c.len() >= 12) {
                            let colors = std::array::from_fn::<_, 3, _>(|i| <[f32; 4]>::try_from(&colors[i*4..i*4+4]).unwrap());
                            let marks = ["color1_end_percent","color1_start_percent","color2_end_percent","color2_start_percent"].map(|x| f(x, 0.0));
                            let (fade_in, fade_out) = (f("fade_in_percent", 0.0), f("fade_out_percent", 1.0));
                            out_emitter.color = (0..=24).map(|i| simple_color(colors, marks, fade_in, fade_out, i as f32 / 24.0)).collect();
                        }
                    }
                    "NiPSysBoxEmitter" | "NiPSysSphereEmitter" | "NiPSysCylinderEmitter" | "NiPSysMeshEmitter" |
                    "NiPSysAgeDeathModifier" | "NiPSysPositionModifier" | "NiPSysBoundUpdateModifier" => {}
                    kind => { unsupported.insert(kind.to_string()); }
                }
            }
            for color in &mut out_emitter.color {
                for i in 0..4 { color[i] = finite(color[i] * initial[i] * if placed && i == 3 { material } else { 1.0 }, 0.0); }
            }
            out.push(out_emitter);
        }
    }
    out
}

fn interval_births(track: Option<&BoolTrack>, default: bool, from: f32, to: f32, rate: impl Fn(f32) -> f32) -> f32 {
    let keys = track.map_or(&[][..], |t| t.keys.as_slice());
    let mut on = keys.iter().rev().find(|(time, _)| *time <= from).or(keys.first())
        .map_or_else(|| track.and_then(|t| t.value).unwrap_or(default), |&(_, on)| on);
    let mut previous = from;
    let mut births = 0.0;
    for (time, next) in keys.iter().copied().filter(|(time, _)| *time > from && *time < to).chain([(to, false)]) {
        if on { births += (time - previous).max(0.0) * rate((time + previous) * 0.5); }
        previous = time;
        on = next;
    }
    births.clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn preserves_a_burst_shorter_than_one_vita_frame() {
        let track = fnv_nif::anim::BoolTrack { value: None, keys: vec![(0.0, true), (1e-5, false)] };
        let births = super::interval_births(Some(&track), true, 0.0, 1.0 / 60.0, |_| 400_000.0);
        assert!((births - 4.0).abs() < 1e-5);
        assert_eq!(super::interval_births(Some(&track), true, 1.0 / 60.0, 2.0 / 60.0, |_| 400_000.0), 0.0);
    }
}

fn rgba(s: &Struct, name: &str, fallback: [f32; 4]) -> [f32; 4] {
    s.floats(name).and_then(|v| v.try_into().ok()).unwrap_or(fallback)
}

fn simple_color(c: [[f32; 4]; 3], [a, b, d, e]: [f32; 4], fade_in: f32, fade_out: f32, t: f32) -> [f32; 4] {
    let mix = |i: usize, j: usize, k: f32| std::array::from_fn(|n| c[i][n] + (c[j][n] - c[i][n]) * k.clamp(0.0, 1.0));
    let mut color = if t < b && b > a { mix(0, 1, (t-a)/(b-a)) } else if t > d && e > d { mix(1, 2, (t-d)/(e-d)) } else { c[1] };
    if fade_in > 0.0 && t < fade_in { color[3] *= t / fade_in; }
    if fade_out < 1.0 && t > fade_out { color[3] *= ((1.0-t)/(1.0-fade_out)).max(0.0); }
    color
}
