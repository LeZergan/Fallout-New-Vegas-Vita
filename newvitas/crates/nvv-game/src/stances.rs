//! Creatures' weapons (`actors/stances.txt`, `nvv-actors --creature-attacks`): the clips a
//! creature rig holds and fires a weapon type with, and the built-in guns of robots,
//! turrets and spitting creatures with the node each shoots from [NVForever
//! engine/nvforever body_weapons.rs, weapons.rs `Stance::load`].

use std::collections::HashMap;
use std::path::Path;

/// An attack clip of a stance and when its shot or blow goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Swing {
    pub clip: String,
    pub length: f32,
    pub release: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Stance {
    /// The rig has a `Weapon` node: only then a built-in melee weapon is used (`attach`).
    pub weapon_node: bool,
    pub aim: Option<String>,
    pub aim_up: Option<String>,
    pub aim_down: Option<String>,
    /// Its reload clip and that clip's length; without one a built-in gun fires on
    /// (`fnv_combat::body_weapon::has_magazine`).
    pub reload: Option<(String, f32)>,
    attacks: Vec<(String, Swing)>,
}

impl Stance {
    /// The clip of attack group `stem` (`fnv_actor::player_clips::attack_clips`: the
    /// weapon's own group, else AttackRight), else the only kind it has.
    pub fn attack(&self, stem: &str) -> Option<&Swing> {
        let of = |g: &str| self.attacks.iter().find(|a| a.0 == g).map(|a| &a.1);
        of(stem).or_else(|| of("attackright")).or_else(|| self.attacks.first().map(|a| &a.1))
    }
}

/// A built-in weapon: the skeleton node it fires from (WEAP NNAM), the limb condition that
/// disables it at 0, and its shot's 3D sound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Embedded {
    pub node: Option<String>,
    pub limb: Option<u16>,
    pub near: f32,
    pub far: f32,
    pub files: Vec<String>,
}

#[derive(Default)]
pub struct Stances {
    /// By rig, then by weapon type (`1hp`, `2hl`).
    pub rigs: HashMap<String, HashMap<String, Stance>>,
    /// Nodes of a rig that hang in its body parts' models: the bone and the place on it.
    pub nodes: HashMap<(String, String), (String, [f32; 3])>,
    pub embedded: HashMap<u32, Embedded>,
}

impl Stances {
    pub fn load(cooked: &Path) -> Self {
        Self::parse(&nvv_cooked::files::read_to_string(cooked.join("actors").join("stances.txt")).unwrap_or_default())
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let some = |f: &str| (f != "-").then(|| f.to_string());
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f[i].parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0);
            match f.first().copied() {
                Some("stance") if f.len() >= 9 => {
                    let st = s.rigs.entry(f[1].into()).or_default().entry(f[2].into()).or_default();
                    (st.weapon_node, st.aim, st.aim_up, st.aim_down) = (f[3] == "1", some(f[4]), some(f[5]), some(f[6]));
                    st.reload = some(f[7]).map(|c| (c, n(8))).filter(|r| r.1 > 0.0);
                }
                Some("attack") if f.len() >= 7 => {
                    let swing = Swing { clip: f[4].into(), length: n(5).max(0.05), release: n(6) };
                    s.rigs.entry(f[1].into()).or_default().entry(f[2].into()).or_default().attacks.push((f[3].into(), swing));
                }
                Some("node") if f.len() >= 7 => {
                    s.nodes.insert((f[1].into(), f[2].to_ascii_lowercase()), (f[3].into(), [n(4), n(5), n(6)]));
                }
                Some("embedded") if f.len() >= 7 => {
                    let Ok(id) = u32::from_str_radix(f[1], 16) else { continue };
                    let files = if f[6] == "-" { Vec::new() } else { f[6].split(',').map(|x| format!("sound/{x}")).collect() };
                    s.embedded.insert(id, Embedded { node: some(f[2]), limb: f[3].parse().ok(), near: n(4), far: n(5).max(1.0), files });
                }
                _ => {}
            }
        }
        s
    }

    /// Where on rig `rig` its weapon `weapon` fires from: the bone and the place on it.
    pub fn muzzle(&self, rig: &str, weapon: u32) -> Option<(&str, [f32; 3])> {
        let node = self.embedded.get(&weapon)?.node.as_deref()?;
        Some(self.nodes.get(&(rig.to_string(), node.to_ascii_lowercase())).map_or((node, [0.0; 3]), |(b, at)| (b.as_str(), *at)))
    }

    /// The clips `gun` is held and fired with on `rig`: a creature's own, or none where it
    /// has no stance for the weapon (a person's clips are for a person's bones). False for a
    /// person's rig, which keeps the weapon's clips.
    pub fn dress(&self, rig: &str, gun: &mut crate::arms::NpcGun) -> bool {
        let Some(types) = self.rigs.get(rig) else { return false };
        let st = types.get(&gun.prefix);
        let swing = st.and_then(|s| s.attack(&gun.stem));
        gun.aim_clip = st.and_then(|s| s.aim.clone());
        gun.attack_clip = swing.map(|a| a.clip.clone());
        gun.attack_length = swing.map(|a| a.length);
        gun.reload_clip = st.and_then(|s| s.reload.as_ref()).map(|r| r.0.clone());
        gun.sights = None;
        (gun.aim_up_clip, gun.aim_down_clip) = (st.and_then(|s| s.aim_up.clone()), st.and_then(|s| s.aim_down.clone()));
        (gun.run_clip, gun.block_clip, gun.step_clips) = (None, None, Default::default());
        true
    }
}

/// The attack group a weapon's record names (`fnv_actor::player_clips::attack_stem`).
pub fn attack_stem(attack: Option<&str>) -> String {
    match attack.map(str::to_ascii_lowercase) {
        Some(a) if a.starts_with("attack") => a,
        _ => "attackright".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "stance bot.nvb 1hp 0 aim.nvk up.nvk - load.nvk 3.0\nattack bot.nvb 1hp attackleft l.nvk 0.5 0.1 - -\nattack bot.nvb 1hp attackright r.nvk 0.6 0.2 - -\nnode bot.nvb ProjectileNode_RHandLaser Bip01_R_Forearm 16.7 -1.8 -0.1\nembedded 00018B9E ProjectileNode_RHandLaser 28 850 2900 a.wav,b.wav\nembedded 00046BDD ProjectileNode_Stinger 26 100 900 -\n";

    #[test]
    fn a_creature_fires_its_weapon_with_its_own_clips_and_from_its_own_node() {
        let s = Stances::parse(TEXT);
        let st = &s.rigs["bot.nvb"]["1hp"];
        assert_eq!(st.attack("attackleft").unwrap().clip, "l.nvk");
        assert_eq!(st.attack("attackspin").unwrap().clip, "r.nvk");
        assert_eq!(s.muzzle("bot.nvb", 0x18B9E), Some(("Bip01_R_Forearm", [16.7, -1.8, -0.1])));
        assert_eq!(s.muzzle("fly.nvb", 0x46BDD), Some(("ProjectileNode_Stinger", [0.0; 3])));
        assert_eq!(s.embedded[&0x18B9E].files, ["sound/a.wav", "sound/b.wav"]);
        let mut gun = crate::arms::NpcGun { prefix: "1hp".into(), stem: "attackleft".into(), aim_clip: Some("person.nvk".into()), ..Default::default() };
        assert!(!s.dress("person.nvb", &mut gun) && gun.aim_clip.as_deref() == Some("person.nvk"));
        assert!(s.dress("bot.nvb", &mut gun));
        assert_eq!((gun.aim_clip.as_deref(), gun.attack_clip.as_deref(), gun.attack_length), (Some("aim.nvk"), Some("l.nvk"), Some(0.5)));
        gun.prefix = "2hl".into();
        assert!(s.dress("bot.nvb", &mut gun) && gun.aim_clip.is_none() && gun.attack_clip.is_none());
    }
}
