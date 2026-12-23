//! Where a weapon hangs while it is put away (`actors/holsters.txt`), by skeleton and
//! weapon type: `<prefix>holster.kf` names the bone (its last `prn:` key) and its `Weapon`
//! track the place on it; the draw's `Attach` key and the put-away's `Detach` key say when
//! the weapon changes between there and the hand [NVForever docs/spec-notes/actors.md §9.2,
//! `fnv_actor::weapon::{ClipFacts, mount_bones}`].
//!
//! - `holster <rig> <prefix> <bone> <draw clip|-> <s> <attach s> <put-away clip|-> <s>
//!   <detach s> <x y z> <qw qx qy qz>`; the two times are the clip frames either side of
//!   the jump, so no in-between place is ever shown.

use crate::{pose_of, short_hash, Out};
use fnv_actor::weapon::{mount_bones, AnimType, ClipFacts, EquipClip, StanceFacts};
use std::collections::BTreeSet;

pub fn cook(out: &mut Out) -> Result<String, String> {
    let actors = out.dir.join(nvv_cooked::actors::ACTOR_DIR);
    let roster = std::fs::read_to_string(actors.join("actors.txt")).map_err(|e| e.to_string())?;
    let rigs: BTreeSet<&str> = roster.lines().filter_map(|l| l.split_whitespace().nth(9)).collect();
    let assets = out.vfs.list("meshes\\");
    let prefixes: BTreeSet<&str> = AnimType::ALL.iter().map(|a| a.prefix()).collect();
    let (mut text, mut rows) = (String::new(), 0);
    for path in assets.iter().filter(|p| p.rsplit_once('\\').is_some_and(|(_, n)| n.starts_with("skeleton") && n.ends_with(".nif"))) {
        let rig = format!("{}.nvb", short_hash(path));
        if !rigs.contains(rig.as_str()) {
            continue;
        }
        let (folder, _) = path.rsplit_once('\\').unwrap();
        let Some(bytes) = out.vfs.read(path) else { continue };
        let Ok(sk) = crate::skeleton(&bytes, &out.schema) else { continue };
        let Some(&weapon) = sk.by_name.get("Weapon") else { continue };
        for prefix in &prefixes {
            let mut facts = StanceFacts::new();
            let mut hung = None;
            for (kind, name) in [(EquipClip::Holster, "holster"), (EquipClip::Equip, "equip"), (EquipClip::Aim, "aim"), (EquipClip::Unequip, "unequip")] {
                let Some(b) = [folder.to_string(), format!("{folder}\\specialanims")].iter().find_map(|f| out.vfs.read(&format!("{f}\\{prefix}{name}.kf"))) else { continue };
                let Ok(file) = fnv_nif::file::NifFile::parse(&b, Some(&out.schema)) else { continue };
                let dec = fnv_nif::scene::Decoded::new(&file, &b, &out.schema);
                let Some(seq) = fnv_nif::anim::sequences(&file, &dec).into_iter().next() else { continue };
                facts.insert(kind, ClipFacts::from_parts(seq.start_time, seq.stop_time, &seq.text_keys));
                if kind == EquipClip::Holster {
                    hung = seq.tracks.iter().find(|t| t.node_name.as_deref() == Some("Weapon")).and_then(|t| match &t.data {
                        fnv_nif::anim::TrackData::Transform(tt) => {
                            let bind = pose_of(&sk.bones[weapon].local);
                            Some((tt.translation.sample(seq.stop_time).unwrap_or(bind.t), tt.rotation_at(seq.stop_time).unwrap_or(bind.q)))
                        }
                        _ => None,
                    });
                }
            }
            let Some((t, q)) = hung else { continue };
            let (bone, _) = mount_bones(&facts, "Bip01 R Hand");
            if !sk.by_name.contains_key(&bone) {
                eprintln!("{path}: {prefix} hangs from {bone}, which is not there");
                continue;
            }
            let mut change = |c: EquipClip, name: &str, late: bool| {
                let Some(f) = facts.get(&c) else { return "- 0 0".to_string() };
                let at = f.duration * f.switch.unwrap_or(0.5) * crate::FPS;
                let at = if late { (at - 0.01).ceil() } else { (at + 0.01).floor() } / crate::FPS;
                let paths = [format!("{folder}\\{prefix}{name}.kf"), format!("{folder}\\specialanims\\{prefix}{name}.kf")];
                let clip = out.clip(folder, &format!("holster:{rig}:{prefix}{name}"), &paths, &sk);
                format!("{} {:.3} {at:.3}", clip.as_deref().unwrap_or("-"), f.duration)
            };
            let (draw, stow) = (change(EquipClip::Equip, "equip", true), change(EquipClip::Unequip, "unequip", false));
            text += &format!("holster {rig} {prefix} {} {draw} {stow} {:.4} {:.4} {:.4} {:.5} {:.5} {:.5} {:.5}\n",
                bone.replace(' ', "_"), t[0], t[1], t[2], q[0], q[1], q[2], q[3]);
            rows += 1;
        }
    }
    std::fs::write(actors.join("holsters.txt"), &text).map_err(|e| e.to_string())?;
    Ok(format!("holsters: {rows} places for a weapon put away"))
}
