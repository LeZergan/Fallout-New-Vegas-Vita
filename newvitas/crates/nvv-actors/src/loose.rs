//! `--loose`: the loose objects of the Mojave and the cooked interiors (`nvv_cooked::loose`)
//! to `actors/loose.txt`, each with its model cooked on its own (`actors/models`), which the
//! cell cook leaves out of its bake by the same rule: items the player takes with
//! Activate, and references whose collision is one dynamic body (held, dropped, thrown).

use crate::{weapon, Out};
use fnv_esm::LoadOrder;
use fnv_sim::{FormId, FormStore};
use fnv_world::WorldIndex;
use nvv_cooked::loose::{kind, Bodies, BodyShape, ItemLook, Loose, Part};
use std::collections::{HashMap, HashSet};

/// The model path a base form is drawn with in the world (`MODL`; an armour's `MOD2`, its
/// male world model, as the cell cook's `nvv_esm::typed` model rule; a weapon without
/// `MODL`, worn on the hands, its `MOD4` world object: brass knuckles, gauntlets).
pub(crate) fn model_path(lo: &LoadOrder, base: u32, sig: [u8; 4]) -> Option<String> {
    let (_, rec) = fnv_world::fields::winner(lo, base)?;
    let subs = rec.subrecords().ok()?;
    let path = |want: &[u8; 4]| {
        let s = subs.iter().find(|s| &s.sig == want)?;
        let m: String = s.data.split(|&b| b == 0).next()?.iter().map(|&b| b as char).collect();
        let m = m.trim().to_string();
        (!m.is_empty()).then_some(m)
    };
    match &sig {
        b"ARMO" => path(b"MOD2"),
        b"WEAP" => path(b"MODL").or_else(|| path(b"MOD4")),
        _ => path(b"MODL"),
    }
}

/// A model's collision as counted for loose objects, and its dynamic body's mass.
fn bodies(out: &mut Out, path: &str) -> (Bodies, f32) {
    let Some(bytes) = out.vfs.read(path) else { return (Bodies::default(), 0.0) };
    let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)) else { return (Bodies::default(), 0.0) };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &dec);
    let dynamic: Vec<&fnv_collide::shape::CollisionObject> = objects.iter().filter(|o| o.motion == fnv_collide::shape::Motion::Dynamic && o.layer as i64 != nvv_cooked::loose::LAYER_NONCOLLIDABLE).collect();
    let mass = dynamic.first().map_or(0.0, |o| o.mass).max(0.0);
    (Bodies { dynamic: dynamic.len(), other: objects.len() - dynamic.len() }, if mass.is_finite() { mass } else { 0.0 })
}

/// The convex pieces of a shape under `iso` (model units).
fn pieces(shape: &fnv_collide::shape::Shape, iso: &fnv_collide::shape::Iso, out: &mut Vec<Part>) {
    use fnv_collide::shape::Shape;
    match shape {
        Shape::Sphere { radius } => out.push(Part::Ball { at: iso.translation, radius: *radius }),
        Shape::Capsule { a, b, radius } => out.push(Part::Capsule { a: iso.apply(*a), b: iso.apply(*b), radius: *radius }),
        Shape::Compound { children } => children.iter().for_each(|(at, s)| pieces(s, &iso.compose(at), out)),
        Shape::Box { .. } | Shape::ConvexHull { .. } | Shape::TriMesh { .. } => {
            let mut points = Vec::new();
            shape.bound_points(iso, &mut |p| points.push(p));
            out.push(Part::Hull(outermost(points)));
        }
    }
}

/// At most [`BodyShape::POINTS`] of `points`: with more, the farthest one each way of a
/// sphere of directions (their hull is the shape's to within a few hundredths).
fn outermost(points: Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    let n = BodyShape::POINTS;
    if points.len() <= n {
        return points;
    }
    let mut keep: Vec<usize> = (0..n)
        .filter_map(|i| {
            let z = 1.0 - (2 * i + 1) as f32 / n as f32;
            let (r, a) = ((1.0 - z * z).sqrt(), i as f32 * 2.399_963_2);
            let d = [r * a.cos(), r * a.sin(), z];
            let along = |p: &[f32; 3]| p[0] * d[0] + p[1] * d[1] + p[2] * d[2];
            (0..points.len()).max_by(|&a, &b| along(&points[a]).total_cmp(&along(&points[b])))
        })
        .collect();
    keep.sort();
    keep.dedup();
    keep.into_iter().map(|k| points[k]).collect()
}

/// The collision a model falls and rolls with: its one dynamic body's.
fn body_shape(out: &mut Out, path: &str) -> Option<BodyShape> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &dec);
    let o = objects.iter().find(|o| o.motion == fnv_collide::shape::Motion::Dynamic && o.layer as i64 != nvv_cooked::loose::LAYER_NONCOLLIDABLE)?;
    let mut parts = Vec::new();
    pieces(&o.shape, &o.node_transform.compose(&o.body_transform), &mut parts);
    parts.retain(|p| !matches!(p, Part::Hull(v) if v.len() < 4));
    parts.truncate(BodyShape::PARTS);
    let material = o.material.and_then(|m| u8::try_from(m).ok());
    let s = BodyShape { layer: o.layer, friction: o.friction.max(0.0), restitution: o.restitution.max(0.0), shell: o.shell.max(0.0), material, parts };
    // What the game reads back is what counts.
    BodyShape::parse(&s.line("-")).map(|(_, s)| s)
}

/// Cooks `actors/loose.txt`; returns a summary.
pub fn cook(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &WorldIndex, forms: &FormStore, interiors: &HashSet<u32>, worlds: &[u32], out: &mut Out) -> String {
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    // Those scripts disable or enable (`nvv-actors --objects` writes the list).
    let scripted = nvv_cooked::loose::ScriptToggled::load(&out.dir);
    // What stands in a cooked place with a model of its own.
    let mut placed = Vec::new();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        let Some(sig) = forms.sig(FormId(base)) else { continue };
        let hidden_door = &sig == b"DOOR" && p.initially_disabled();
        if nvv_cooked::loose::NEVER_LOOSE.contains(&sig) && !hidden_door {
            continue;
        }
        let Some(modl) = model_path(lo, base, sig) else { continue };
        let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
        if path.ends_with(".spt") || nvv_cook::is_marker_model(&path) {
            continue;
        }
        placed.push((r, base, sig, p, place, modl, path));
    }
    // Every item the player can carry, as it lies once dropped: many lie nowhere at the start.
    let mut bases: Vec<FormId> = forms.bases.keys().copied().filter(|&b| forms.item(b).is_some_and(|i| !i.non_playable)).collect();
    bases.sort();
    // (With its own textures over the model's: many kinds of a thing share one model.)
    let swaps_of = |base: u32, sig: [u8; 4]| crate::to_swaps(&fnv_world::alt_textures::alt_textures_of(lo, schema, base, if &sig == b"ARMO" { b"MOD2" } else { b"MODL" }));
    let carried = bases.into_iter().filter_map(|base| {
        let sig = forms.sig(base)?;
        let modl = model_path(lo, base.0, sig)?;
        let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
        (!path.ends_with(".spt") && !nvv_cook::is_marker_model(&path)).then(|| (base, modl, path, swaps_of(base.0, sig)))
    });
    let carried: Vec<(FormId, String, String, Vec<nvv_mesh::swaps::Swap>)> = carried.collect();
    // Per model path: its collision counts and mass.
    let paths: std::collections::BTreeSet<&str> = placed.iter().map(|p| p.6.as_str()).chain(carried.iter().map(|c| c.2.as_str())).collect();
    let paths: Vec<&str> = paths.into_iter().collect();
    let counts = out.on_helpers(&paths, |h, p| bodies(h, p));
    let counted: HashMap<&str, (Bodies, f32)> = paths.iter().copied().zip(counts).collect();
    let mut shown = Vec::new();
    for (r, base, sig, p, place, modl, path) in &placed {
        let (r, base, sig) = (*r, *base, *sig);
        let (b, mass) = counted[path.as_str()];
        let posed = fnv_world::xrgd::stored(lo, r).is_some();
        let off = p.flags & fnv_world::placed::ref_flags::INITIALLY_DISABLED != 0;
        // Shown and hidden by the game (initially disabled, or following an enable parent):
        // drawn here, out of its cell's bake (`nvv_cooked::loose::toggled`).
        let switched = nvv_cooked::loose::toggled(sig, off, p.enable_parent.is_some() || scripted.has(r, base));
        let (item, holdable, fixed) = match kind(sig, b, posed) {
            // Scenery whose model has a dynamic body stands still all the same: the original
            // gives a static or a static collection fixed motion once it is loaded
            // (TESObjectREFR::InitHavok @fnv 0x005768b0, form types 0x20 and 0x21). Drawn
            // here (the cells' bake leaves it out), never held, shot about or pushed.
            Some(_) if matches!(&sig, b"STAT" | b"SCOL") => (false, false, true),
            Some((item, holdable)) => (item, holdable, false),
            None if switched && !posed => (false, false, true),
            None => continue,
        };
        let swaps = swaps_of(base, sig);
        shown.push((r, base, p, place, modl, swaps, mass, item, holdable, fixed, off));
    }
    // The models, many at once ([`weapon::model_swapped`] makes each once and remembers it).
    let mut models: Vec<(&str, &[nvv_mesh::swaps::Swap])> = shown.iter().map(|s| (s.4.as_str(), s.5.as_slice())).chain(carried.iter().map(|c| (c.1.as_str(), c.3.as_slice()))).collect();
    let mut asked = HashSet::new();
    models.retain(|(modl, swaps)| asked.insert((modl.to_ascii_lowercase().replace('/', "\\"), nvv_mesh::swaps::key(swaps))));
    out.on_helpers(&models, |h, (modl, swaps)| drop(weapon::model_swapped(h, modl, weapon::Glow::None, swaps)));
    let mut text = String::new();
    let mut looked: HashSet<String> = HashSet::new();
    let (mut items, mut held, mut disabled, mut no_model, mut fixed_n) = (0, 0, 0, 0, 0);
    for (r, base, p, place, modl, swaps, mass, item, holdable, fixed, off) in shown {
        // Hidden at the start: its own flag, or its parent's state (the opposite of it when
        // the reference follows the parent the other way round).
        let parent_off = p.enable_parent.map(|(parent, opposite)| {
            let off = fnv_world::placed::placement(lo, schema, parent).is_some_and(|q| q.flags & fnv_world::placed::ref_flags::INITIALLY_DISABLED != 0);
            off != opposite
        });
        let hidden = off || parent_off.unwrap_or(false);
        let Ok((model, min, max)) = weapon::model_swapped(out, modl, weapon::Glow::None, &swaps) else {
            no_model += 1;
            continue;
        };
        looked.insert(model.clone());
        let centre = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5, (min[2] + max[2]) * 0.5];
        let half = [((max[0] - min[0]) * 0.5).max(0.5), ((max[1] - min[1]) * 0.5).max(0.5), ((max[2] - min[2]) * 0.5).max(0.5)];
        // Its shown name; none (`-`) for a nameless one (an editor ID is not shown text).
        let name = forms.get(FormId(base)).and_then(|f| f.name.clone()).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "-".into());
        let l = Loose {
            form_id: r,
            base,
            place: place.clone(),
            pos: p.position,
            rot: p.rotation,
            scale: if p.scale > 0.0 && p.scale.is_finite() { p.scale } else { 1.0 },
            model: Some(model),
            mass: if fixed { 0.0 } else { mass },
            centre,
            half,
            item,
            holdable,
            disabled: hidden,
            fixed,
            name,
        };
        text += &l.line();
        text.push('\n');
        items += item as usize;
        held += holdable as usize;
        disabled += hidden as usize;
        fixed_n += fixed as usize;
    }
    let mut looks = String::new();
    let mut unseen = 0;
    for (base, modl, path, swaps) in carried.iter() {
        let (_, mass) = counted[path.as_str()];
        let Ok((model, min, max)) = weapon::model_swapped(out, modl, weapon::Glow::None, swaps) else {
            unseen += 1;
            continue;
        };
        looks += &ItemLook { base: base.0, model: model.clone(), mass, centre: std::array::from_fn(|k| (min[k] + max[k]) * 0.5), half: std::array::from_fn(|k| ((max[k] - min[k]) * 0.5).max(0.5)) }.line();
        looks.push('\n');
        looked.insert(model);
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join(ItemLook::FILE), &looks).expect("item_looks.txt");
    println!("item looks: {} items the player can carry and drop, {unseen} without a usable model", looks.lines().count());
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("loose.txt"), &text).expect("loose.txt");
    format!(
        "loose: {} objects ({items} taken with Activate, {held} that can be held, {fixed_n} shown and hidden by the game, {disabled} hidden at the start), {} models, {no_model} without a usable model",
        text.lines().count(),
        looked.len()
    )
}

/// `actors/loose_shapes.txt`: the collision each model in `loose.txt` and `item_looks.txt`
/// falls with ([`BodyShape`]), beside them (also for a cook made before it was known).
pub fn shapes(lo: &LoadOrder, forms: &FormStore, out: &mut Out) {
    let dir = out.dir.join(nvv_cooked::actors::ACTOR_DIR);
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let (loose, looks) = (read("loose.txt"), read(ItemLook::FILE));
    assert!(!loose.is_empty(), "cook --loose first");
    // Each model and a base drawn with it.
    let mut models: std::collections::BTreeMap<String, u32> = Default::default();
    for l in loose.lines().filter_map(Loose::parse).filter(|l| !l.fixed) {
        if let Some(m) = l.model {
            models.entry(m).or_insert(l.base);
        }
    }
    for l in looks.lines().filter_map(ItemLook::parse) {
        models.entry(l.model).or_insert(l.base);
    }
    let (mut text, mut none, mut points) = (String::new(), 0, 0);
    for (model, base) in &models {
        let path = forms.sig(FormId(*base)).and_then(|sig| model_path(lo, *base, sig)).map(|m| format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\")));
        match path.and_then(|p| body_shape(out, &p)) {
            Some(s) => {
                points += s.parts.iter().map(|p| if let Part::Hull(v) = p { v.len() } else { 0 }).sum::<usize>();
                text += &s.line(model);
                text.push('\n');
            }
            None => none += 1,
        }
    }
    std::fs::write(dir.join(BodyShape::FILE), &text).expect("loose_shapes.txt");
    println!("loose shapes: {} models ({points} hull points), {none} without a dynamic body (their box is used)", text.lines().count());
}

/// Optional supplement for old loose.txt cooks. Only single dynamic wind bodies.
pub fn wind(lo: &LoadOrder, schema: &fnv_esm::Schema, out: &mut Out) {
    let dir = out.dir.join("actors");
    let mut text = String::new();
    for (pi, records) in lo.records.iter().enumerate() {
        for r in records.iter().filter(|r| &r.header.sig == b"WTHR") {
            let Some(id) = lo.to_global(pi, r.header.form_id) else { continue };
            if lo.winner(id).is_some_and(|(_, w)| std::ptr::eq(w, *r)) {
                if let Some(w) = fnv_world::sky::weather(lo, schema, id) {
                    text.push_str(&format!("w {id:08X} {}\n", w.wind_speed));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    for l in std::fs::read_to_string(dir.join("loose.txt")).expect("cook --loose first").lines() {
        let Some(o) = Loose::parse(l) else { continue };
        if !o.holdable || o.fixed || !seen.insert(o.base) { continue; }
        let Some((_, rec)) = lo.winner(o.base) else { continue };
        let Some(path) = model_path(lo, o.base, rec.header.sig) else { continue };
        let Some(bytes) = out.vfs.read(&format!("meshes\\{}", path.to_ascii_lowercase().replace('/', "\\"))) else { continue };
        let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)) else { continue };
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
        let (objects, _) = fnv_collide::nif::collision_objects(&file, &dec);
        for b in objects.iter().filter(|b| b.wind && b.motion == fnv_collide::shape::Motion::Dynamic && b.layer as i64 != nvv_cooked::loose::LAYER_NONCOLLIDABLE) {
            let radius = match &*b.shape { fnv_collide::shape::Shape::Sphere { radius } => *radius, _ => 0.0 };
            text.push_str(&format!("b {:08X} {radius}\n", o.base));
            println!("wind {path} radius {radius}");
        }
    }
    assert!(text.len() <= 65536);
    std::fs::write(dir.join("wind.txt"), text).expect("wind.txt");
}
