//! Creatures' weapons (`actors/stances.txt`): the clips each creature rig holds and fires a
//! weapon type with, and where its built-in ("Embedded Weapon") guns shoot from. The
//! weapons themselves go to `weapon/<id>.txt` beside the player's, without the player's
//! clips and out of `list.txt` (nobody can carry them).
//!
//! NVForever engine/nvforever body_weapons.rs `attach` and weapons.rs `Stance::load`: a
//! creature uses a built-in weapon whose stance its folder has (`<prefix>aim.kf` or
//! `<prefix>holster.kf`, there or in `specialanims`), its shots leave from the node the
//! WEAP's NNAM names, in the skeleton or in a body part's model hung from its `Prn` bone.
//!
//! - `stance <rig> <prefix> <weapon node 0|1> <aim> <up> <down> <reload> <reload length>`
//! - `attack <rig> <prefix> <group> <clip> <length> <release> <up> <down>`
//! - `node <rig> <node name> <bone> <x> <y> <z>`
//! - `embedded <weapon> <node|-> <limb condition|-> <near> <far> <shot sounds|->` (its 3D
//!   shot, WEAP SNAM)

use crate::{short_hash, weapon, Out};
use fnv_actor::weapon::AnimType;
use fnv_esm::{LoadOrder, Schema};
use std::collections::{BTreeMap, BTreeSet};

/// The attack groups `prefix` has among the folder's clips (`2hlattackleft.kf`,
/// `1hmattackright_chop.kf`: group `attackright`), the plain clip before its variants, power
/// attacks and the ones for the sights or an upward or downward aim left out.
fn attack_groups(files: &BTreeMap<String, String>, prefix: &str) -> BTreeMap<String, String> {
    let mut groups: BTreeMap<String, String> = BTreeMap::new();
    for name in files.keys() {
        let Some(stem) = name.strip_prefix(prefix).and_then(|s| s.strip_suffix(".kf")) else { continue };
        if !stem.starts_with("attack") || stem.contains("power") || ["up", "down", "is"].iter().any(|s| stem.ends_with(s)) {
            continue;
        }
        let group = stem.split('_').next().unwrap_or(stem).to_string();
        // In name order the plain clip comes before its `_a` forms.
        groups.entry(group).or_insert_with(|| name.clone());
    }
    groups
}

pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out) -> Result<String, String> {
    let combat = fnv_combat::CombatForms::build(lo, schema);
    let actors = out.dir.join(nvv_cooked::actors::ACTOR_DIR);
    let roster = std::fs::read_to_string(actors.join("actors.txt")).map_err(|e| e.to_string())?;
    let rigs: BTreeSet<&str> = roster.lines().filter_map(|l| l.split_whitespace().nth(9)).collect();
    let assets = out.vfs.list("meshes\\");
    let mut prefixes: BTreeSet<&str> = AnimType::ALL.iter().map(|a| a.prefix()).collect();
    prefixes.remove("h2h");
    let mut text = String::new();
    let (mut stances, mut attacks, mut nodes) = (0, 0, 0);
    let skeletons = assets.iter().filter(|p| {
        p.rsplit_once('\\').is_some_and(|(f, n)| n.starts_with("skeleton") && n.ends_with(".nif") && !f.contains("\\characters\\")) && rigs.contains(format!("{}.nvb", short_hash(p)).as_str())
    });
    for path in skeletons {
        let (folder, _) = path.rsplit_once('\\').unwrap();
        let rig = format!("{}.nvb", short_hash(path));
        let Some(bytes) = out.vfs.read(path) else { continue };
        let Ok(sk) = crate::skeleton(&bytes, &out.schema) else { continue };
        // The folder's own clips, then those of its `specialanims`; its body-part models.
        let prefix_dir = format!("{folder}\\");
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        let mut parts: Vec<&String> = Vec::new();
        for p in &assets {
            let Some(rest) = p.strip_prefix(&prefix_dir) else { continue };
            let name = rest.strip_prefix("specialanims\\").unwrap_or(rest);
            if name.contains('\\') {
                continue;
            }
            if name.ends_with(".kf") {
                if rest == name || !files.contains_key(name) {
                    files.insert(name.to_string(), p.clone());
                }
            } else if name.ends_with(".nif") && !name.starts_with("skeleton") {
                parts.push(p);
            }
        }
        let weapon_node = u8::from(sk.by_name.contains_key("Weapon"));
        for prefix in &prefixes {
            if !files.contains_key(&format!("{prefix}aim.kf")) && !files.contains_key(&format!("{prefix}holster.kf")) {
                continue;
            }
            let mut clip = |out: &mut Out, name: &str| -> Option<String> {
                let p = files.get(name)?;
                out.clip(folder, &format!("stance:{rig}:{name}"), std::slice::from_ref(p), &sk)
            };
            let dash = |c: Option<String>| c.unwrap_or_else(|| "-".into());
            let [aim, up, down] = ["aim", "aimup", "aimdown"].map(|k| dash(clip(out, &format!("{prefix}{k}.kf"))));
            let reload = files.keys().find(|n| n.starts_with(&format!("{prefix}reload"))).cloned().and_then(|n| clip(out, &n));
            let reload_len = reload.as_ref().and_then(|c| out.clip_keys.get(c)).map_or(0.0, |k| k.0);
            text += &format!("stance {rig} {prefix} {weapon_node} {aim} {up} {down} {} {reload_len:.4}\n", dash(reload));
            stances += 1;
            for (group, name) in attack_groups(&files, prefix) {
                let Some(c) = clip(out, &name) else { continue };
                let (len, keys) = out.clip_keys.get(&c).cloned().unwrap_or_default();
                let release = keys.iter().find(|(_, k)| k.lines().any(|l| ["release", "hit", "fire"].iter().any(|w| l.trim().eq_ignore_ascii_case(w)))).map_or(0.0, |k| k.0);
                let [up, down] = ["up", "down"].map(|k| dash(clip(out, &format!("{prefix}{group}{k}.kf"))));
                text += &format!("attack {rig} {prefix} {group} {c} {len:.4} {release:.4} {up} {down}\n");
                attacks += 1;
            }
        }
        for p in parts {
            let Some((bone, found)) = out.vfs.read(p).and_then(|b| nvv_mesh::projectile_nodes(&b, &out.schema)) else { continue };
            if found.is_empty() || !sk.by_name.contains_key(&bone) {
                continue;
            }
            for (name, at) in found {
                text += &format!("node {rig} {} {} {:.3} {:.3} {:.3}\n", name.replace(' ', "_"), bone.replace(' ', "_"), at[0], at[1], at[2]);
                nodes += 1;
            }
        }
    }
    // The built-in weapons: their numbers, sounds, projectile and blast.
    let listing = out.vfs.list("sound\\fx\\");
    let fx = fnv_combat::fx::FxForms::build(lo, schema);
    let soun = weapon::build_soun_index(lo);
    std::fs::create_dir_all(out.dir.join("weapon")).map_err(|e| e.to_string())?;
    let mut embedded: Vec<_> = combat.weapons.iter().filter(|(_, w)| w.embedded).collect();
    embedded.sort_by_key(|(id, _)| id.0);
    let (mut cooked, mut sounds) = (0, std::collections::HashMap::new());
    for (id, w) in embedded {
        let limb = w.embedded_limb.map_or("-".to_string(), |l| l.to_string());
        let shot = fnv_world::fields::winner(lo, id.0)
            .and_then(|(pi, rec)| {
                let subs = rec.subrecords().ok()?;
                let d = &subs.iter().find(|s| &s.sig == b"SNAM")?.data;
                fnv_world::fields::global(lo, pi, u32::from_le_bytes(d.get(..4)?.try_into().ok()?))
            })
            .and_then(|s| crate::sound_files(lo, out, s, &mut sounds, &listing))
            .unwrap_or_else(|| "200 4000 -".into());
        text += &format!("embedded {:08X} {} {limb} {shot}\n", id.0, w.embedded_node.as_deref().unwrap_or("-").replace(' ', "_"));
        match weapon::cook_weapon_with(lo, schema, &combat, out, *id, &listing, &soun) {
            Ok(t) => {
                let prefix = w.anim_type.as_deref().and_then(AnimType::from_name).map_or("1hp", |a| a.prefix());
                let melee = if matches!(prefix, "1hm" | "2hm" | "h2h") { format!("melee {:.3}\n", if w.reach > 0.0 { w.reach } else { 1.0 }) } else { String::new() };
                let file = t + &format!("prefix {prefix}\n") + &melee + &weapon::weapon_fx(lo, &combat, &fx, out, *id, w, "", &listing);
                std::fs::write(out.dir.join("weapon").join(format!("{:08X}.txt", id.0)), file).map_err(|e| e.to_string())?;
                cooked += 1;
            }
            Err(e) => eprintln!("{:08X}: {e}", id.0),
        }
    }
    std::fs::write(actors.join("stances.txt"), text).map_err(|e| e.to_string())?;
    Ok(format!("stances: {stances} on creature rigs with {attacks} attacks, {nodes} muzzle nodes in body parts, {cooked} built-in weapons"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attack_group_takes_its_plain_clip_and_leaves_out_aims_and_power_attacks() {
        let files: BTreeMap<String, String> = ["1hpattackright.kf", "1hpattackright_2.kf", "1hpattackrightup.kf", "1hpattackrightdown.kf", "1hpaim.kf", "2hlattackleft.kf", "1hmattackright_chop.kf", "1hmattackpower.kf"].iter().map(|n| (n.to_string(), n.to_string())).collect();
        let groups = |p: &str| attack_groups(&files, p).into_iter().collect::<Vec<_>>();
        assert_eq!(groups("1hp"), [("attackright".to_string(), "1hpattackright.kf".to_string())]);
        assert_eq!(groups("1hm"), [("attackright".to_string(), "1hmattackright_chop.kf".to_string())]);
        assert!(groups("2hr").is_empty());
    }
}
