// SPDX-License-Identifier: GPL-3.0-or-later
//! Weapon KF transforms belong to the equipped NIF's nodes. Bake model-space
//! deltas so the existing skin shader can move parts in the same draw calls.
//! NiControllerSequence::AttachInterpolators @fnv 0x00a30900
//! (gamebryo2.2/corelibs/nianimation/nicontrollersequence.cpp).
use crate::{pose_of, short_hash, AnimFile, Out, Pose};
use fnv_nif::{anim::TrackData, scene::SceneObject};
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;

#[derive(Default)]
pub struct Rig {
    pub chains: Vec<Vec<(usize, String, Pose)>>,
    /// Every node counts, not only a weapon's moving parts (named `##...`): a held object.
    pub every: bool,
}

impl Rig {
    pub fn slot(&mut self, shape: &SceneObject, nodes: &HashMap<usize, &SceneObject>) -> u8 {
        let mut next = shape.parent;
        let mut chain = Vec::new();
        while let Some(node) = next.and_then(|i| nodes.get(&i)) {
            if node.parent.is_none() { break; } // mesh extractor discards the root
            if chain.len() >= 32 { return 0; }
            chain.push((node.block, node.name.as_deref().unwrap_or("").to_ascii_lowercase(), pose_of(&node.transform)));
            next = node.parent;
        }
        if chain.is_empty() || !self.every && !chain.iter().any(|(_, name, _)| name.starts_with("##")) { return 0; }
        if let Some(i) = self.chains.iter().position(|c| c[0].0 == chain[0].0) { return i as u8 + 1; }
        if self.chains.len() >= 31 { return 0; }
        self.chains.push(chain);
        self.chains.len() as u8
    }
}

fn matrix(p: &Pose) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::splat(p.s),
        Quat::from_xyzw(p.q[1], p.q[2], p.q[3], p.q[0]), p.t.into())
}

fn bake(rig: &Rig, bytes: &[u8], schema: &fnv_nif::schema::Schema) -> Option<AnimFile> {
    let file = fnv_nif::file::NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, bytes, schema);
    let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next()?;
    let seconds = seq.stop_time - seq.start_time;
    if !(0.001..=60.0).contains(&seconds) { return None; }
    let mut tracks = HashMap::new();
    for tr in &seq.tracks {
        if let (Some(name), TrackData::Transform(t)) = (&tr.node_name, &tr.data) {
            tracks.entry(name.to_ascii_lowercase()).or_insert(t);
        }
    }
    let mut bindings = Vec::new();
    for (i, chain) in rig.chains.iter().enumerate() {
        if !chain.iter().any(|(_, n, _)| tracks.contains_key(n)) { continue; }
        let bind = chain.iter().rev().fold(Mat4::IDENTITY, |m, (_, _, p)| m * matrix(p));
        if bind.determinant().abs() < 1e-8 { continue; }
        bindings.push(((i + 1) as u16, chain, bind.inverse()));
    }
    if bindings.is_empty() { return None; }
    let last = ((seconds * 30.).round() as usize).max(1);
    let fps = last as f32 / seconds;
    let mut frames = Vec::with_capacity(last + 1);
    for f in 0..=last {
        let t = if f == last { seq.stop_time } else { seq.start_time + f as f32 / fps };
        let mut frame = Vec::with_capacity(bindings.len());
        for (_, chain, inv) in &bindings {
            let mut world = Mat4::IDENTITY;
            for (_, name, bind) in chain.iter().rev() {
                let mut p = bind.clone();
                if let Some(tt) = tracks.get(name) {
                    p.t = tt.translation.sample(t).unwrap_or(p.t);
                    p.q = tt.rotation_at(t).unwrap_or(p.q);
                }
                world *= matrix(&p);
            }
            let delta = world * *inv;
            if !delta.is_finite() { return None; }
            let (_, q, pos) = delta.to_scale_rotation_translation();
            let q = q.normalize();
            if !q.is_finite() { return None; }
            frame.push(Pose { t: pos.to_array(), q: [q.w, q.x, q.y, q.z], s: 1. });
        }
        frames.push(frame);
    }
    Some(AnimFile { bones: bindings.iter().map(|b| b.0).collect(), frames: frames.into(), fps })
}

/// Whether every part stays at its place in the model for the whole clip: the rigid model
/// then does (one bone, no palette to pose).
fn still(a: &AnimFile) -> bool {
    a.frames.iter().flatten().all(|p| p.t.iter().all(|v| v.abs() < 0.01) && p.q[0].abs() > 0.999_99)
}

// Folder packs index a 16-digit hex basename. Keep the rig and rigid
// model distinct even after loose files are packed.
pub fn model_file(model: &str) -> String {
    format!("{}.nvm", short_hash(&format!("joint-{model}")))
}

/// The clip `path` gives the moving parts of the cooked `model`; None when they rest in it.
pub fn parts_clip(out: &mut Out, model: &str, path: &str) -> Option<String> {
    let rig = out.weapon_rigs.get(model)?.clone();
    let anim = bake(&rig, &out.vfs.read(path)?, &out.schema)?;
    if still(&anim) {
        return None;
    }
    let name = format!("{}.nvk", short_hash(&format!("joint|{model}|{path}")));
    out.write_packed("anims", &name, anim);
    Some(name)
}

pub fn cook(out: &mut Out, models: &str, clips: &str) -> String {
    let mut text = String::new();
    // Those of the player's own view move there, the others on the body; a weapon without
    // models for the view shows the others in it too.
    let own = models.lines().any(|l| l.starts_with("fp_model "));
    let mut seen: Vec<(&str, bool, bool)> = Vec::new();
    for l in models.lines() {
        let Some((key, rest)) = l.split_once(' ').filter(|(k, _)| ["model", "model_mod", "fp_model", "fp_model_mod"].contains(k)) else { continue };
        let Some(model) = rest.split_whitespace().last() else { continue };
        let (fp, tp) = (key.starts_with("fp_") || !own, !key.starts_with("fp_"));
        match seen.iter_mut().find(|s| s.0 == model) {
            Some(s) => (s.1, s.2) = (s.1 || fp, s.2 || tp),
            None => seen.push((model, fp, tp)),
        }
    }
    for (model, fp, tp) in seen {
        let Some(rig) = out.weapon_rigs.get(model) else { continue };
        text += &format!("fp_rig_{model} {}\n", model_file(model));
        for (key, clip) in clips.lines().filter_map(|l| l.split_once(' ')).filter(|(k, _)| nvv_cooked::actors::WEAPON_MOTIONS.iter().any(|m| k.get(3..) == Some(*m)) && if k.starts_with("fp_") { fp } else { tp }) {
            let Some(path) = out.clip_paths.get(clip) else { continue };
            let made = out.made.motions.get(format!("{model}|{clip}"), || {
                let anim = bake(rig, &out.vfs.read(path)?, &out.schema)?;
                if still(&anim) { return None; }
                let name = format!("{}.nvk", short_hash(&format!("joint|{model}|{clip}")));
                out.write_packed("anims", &name, anim);
                Some(name)
            });
            let Some(name) = made else { continue };
            let line = format!("{}_parts_{model}_{clip} {name}\n", &key[..2]);
            if !text.contains(&line) { text += &line; }
        }
    }
    text
}
