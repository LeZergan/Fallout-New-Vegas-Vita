// SPDX-License-Identifier: GPL-3.0-or-later
//! The things people hold while an idle plays (ANIO records): Doc Mitchell's Reflectron, a
//! broom, a cigarette. `AnimIdle::AnimIdle` @fnv 0x004965d0 hangs an idle's objects on the
//! actor's skeleton, at the bone the model's `Prn` names [NVForever idles.md §10], and drives
//! their own nodes by the idle's clip (`NiControllerSequence::AttachInterpolators` @fnv
//! 0x00a30900). None of it was drawn: the doctor held out an empty hand.
//!
//! Written: `actors/held.txt`, a line an object: `<IDLE, hex> <model> <its parts' clip, or -> <bone>`.

use crate::weapon::{model_glowing, Glow};
use crate::Out;
use fnv_actor::idle::{Idles, ModelKind};
use fnv_esm::{LoadOrder, Schema};

/// The bone the model at `path` hangs from; the skeleton's root without one.
fn hangs_from(out: &mut Out, path: &str) -> Option<String> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    Some(fnv_actor::mesh::root_prn(&dec).unwrap_or_else(|| "Bip01".into()))
}

pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out) -> String {
    let idles = Idles::build(lo, schema);
    let mut issues = fnv_sim::extract::Issues::default();
    let all = fnv_actor::idle::anim_objects(lo, schema, &mut issues);
    let mut lines = Vec::new();
    let (mut moving, mut failed) = (0usize, 0usize);
    for a in &all {
        let (Some(idle), Some(path)) = (a.idle, a.model.as_deref()) else { continue };
        let Some(kf) = idles.idles.get(&idle).filter(|i| i.model_kind() == ModelKind::Kf).and_then(|i| i.model_path()) else { continue };
        let path = path.to_ascii_lowercase().replace('/', "\\");
        let made = hangs_from(out, &path).ok_or(format!("missing {path}")).and_then(|bone| Ok((bone, model_glowing(out, path.trim_start_matches("meshes\\"), Glow::None)?)));
        let (bone, model) = match made {
            Ok(m) => m,
            Err(e) => {
                eprintln!("prop {}: {e}", a.id);
                failed += 1;
                continue;
            }
        };
        let parts = crate::weapon_motion::parts_clip(out, &model, &kf);
        moving += usize::from(parts.is_some());
        let model = if parts.is_some() { crate::weapon_motion::model_file(&model) } else { model };
        lines.push(format!("{:08X} {model} {} {bone}\n", idle.0, parts.as_deref().unwrap_or("-")));
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors folder");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join(nvv_cooked::actors::HELD_FILE), lines.concat()).expect("held.txt");
    format!("props: {} things held while an idle plays, {moving} of them moved by its clip, {failed} not read, of {} records", lines.len(), all.len())
}
