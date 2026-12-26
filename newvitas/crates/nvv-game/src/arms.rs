//! Hostile actors and their guns (`actors/arms.txt`, made by `nvv-hostility` and `nvv-actors
//! --arms`): who attacks the player at the start of a new game by NVForever's rules
//! (Aggression against the faction relation…), and the ranged weapon each fights with.

use std::collections::HashMap;
use std::path::Path;

/// A carried weapon with a committed attack instead of the firearm aim/fire cycle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Attack {
    Melee { reach: f32 },
    Throw { min: f32, max: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct TimedAttack {
    pub kind: Attack,
    pub contact: f32,
    pub duration: f32,
}

impl TimedAttack {
    pub fn new(kind: Attack, contact: Option<f32>, duration: f32) -> Self {
        let duration = duration.max(0.25);
        let contact = contact.filter(|t| *t > 0.0).unwrap_or(duration * 0.5);
        Self { kind, contact: contact.min(duration), duration }
    }
}

/// `fCombatIronSightsDistance`, game units: the exe's default (.rdata 0x010231a0), which no
/// plugin sets.
pub const SIGHTS_DISTANCE: f32 = 512.0;

/// A gun held up to the eye (the `AimIS` clips on the human skeleton), and from how far its
/// target is on: [`SIGHTS_DISTANCE`] times the weapon's Sight Usage
/// (HighProcess::AimAtTarget @fnv 0x008f74c0, fallout/ai/highprocess.cpp).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sights {
    pub from: f32,
    pub aim: String,
    pub attack: Option<String>,
    pub up: Option<String>,
    pub down: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NpcGun {
    /// One-bone model in `actors/models`, held at the skeleton's `Weapon` node.
    pub model: String,
    pub damage: f32,
    pub delay: f32,
    /// The spread cone's median angle (degrees).
    pub spread: f32,
    /// How far it is fired from.
    pub range: f32,
    /// The shot's 3D sound: attenuation distances and takes under `sound/`.
    pub min: f32,
    pub max: f32,
    pub files: Vec<String>,
    /// The weapon type's clips on the human skeleton: holding it out, firing, running with
    /// it (`clips` lines; None where missing).
    pub aim_clip: Option<String>,
    pub attack_clip: Option<String>,
    pub run_clip: Option<String>,
    /// Holding a block (fists and melee weapons; `{prefix}blockidle.kf`).
    pub block_clip: Option<String>,
    /// Aiming up and down (laid over the aim by the pitch to the target).
    pub aim_up_clip: Option<String>,
    pub aim_down_clip: Option<String>,
    /// Aimed down its sights at a target far enough off.
    pub sights: Option<Sights>,
    /// How an NPC paces its shots, from the weapon's record once the game's rules have
    /// it (`paced`): automatic weapons fire in bursts at `fire_rate`; after a
    /// semi-automatic shot the NPC waits the weapon's Semi-Automatic Fire Delay
    /// (min, max) besides `delay` [NVForever combat-rules.md §4.1, `npc_combat`].
    pub paced: bool,
    pub automatic: bool,
    pub fire_rate: f32,
    pub semi_delay: [f32; 2],
    /// Projectiles a shot (a shotgun's pellets), from the record (with `paced`).
    pub pellets: u32,
    /// Its ranges, from the weapon's record (with `paced`).
    pub reach: crate::tactics::Reach,
    /// The weapon type's walks while it faces its target: forward, back, left, right.
    pub step_clips: [Option<String>; 4],
    /// The weapon type (`1hp`) and its attack's group (`attackright`), which pick a
    /// creature's own clips (`crate::stances`), and what those give: the attack clip's
    /// length and the reload clip.
    pub prefix: String,
    pub stem: String,
    pub attack_length: Option<f32>,
    pub reload_clip: Option<String>,
    /// Between which times its attack clip goes round while it is fired (`crate::levels`).
    pub spin: Option<(f32, f32)>,
}

#[derive(Default)]
pub struct Arms {
    pub guns: HashMap<u32, NpcGun>,
    pub attacks: HashMap<u32, TimedAttack>,
    /// A melee weapon's power attack in a person's hands: its clip and timings.
    pub power: HashMap<u32, (String, TimedAttack)>,
    /// Hostile actors by reference, with their gun (None: they fight up close).
    pub hostile: HashMap<u32, Option<u32>>,
    /// A person turning on the spot, left and right (`turn` line).
    pub turn: Option<(String, String)>,
}

impl Arms {
    pub fn parse(text: &str) -> Arms {
        let mut a = Arms::default();
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        let mut last = None;
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.first().copied() {
                Some("weapon") if f.len() >= 10 => {
                    let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                    if let Some(id) = hex(f[1]) {
                        let files = if f[9] == "-" { Vec::new() } else { f[9].split(',').map(|s| format!("sound/{s}")).collect() };
                        a.guns.insert(id, NpcGun { model: f[2].to_string(), damage: n(3).max(1.0), delay: n(4).max(0.05), spread: n(5), range: n(6).max(300.0), min: n(7), max: n(8).max(1.0), files, aim_clip: None, attack_clip: None, run_clip: None, block_clip: None, aim_up_clip: None, aim_down_clip: None, paced: false, automatic: false, fire_rate: 0.0, semi_delay: [0.0; 2], pellets: 1, ..Default::default() });
                        last = Some(id);
                    }
                }
                // The clips of the weapon on the line before.
                Some("clips") if f.len() >= 4 => {
                    let c = |i: usize| (f[i] != "-").then(|| f[i].to_string());
                    if let Some(g) = last.and_then(|id| a.guns.get_mut(&id)) {
                        g.aim_clip = c(1);
                        g.attack_clip = c(2);
                        g.run_clip = c(3);
                        // Since the block's: `clips <aim> <attack> <run> <block> <prefix>`.
                        if f.len() >= 6 {
                            g.block_clip = c(4);
                        }
                        if f.len() >= 8 {
                            g.aim_up_clip = c(5);
                            g.aim_down_clip = c(6);
                        }
                    }
                }
                Some("turn") if f.len() >= 3 => {
                    a.turn = Some((f[1].to_string(), f[2].to_string()));
                }
                Some("hostile") if f.len() >= 3 => {
                    if let Some(r) = hex(f[1]) {
                        a.hostile.insert(r, hex(f[2]));
                    }
                }
                _ => {}
            }
        }
        a
    }

    pub fn load(dir: &Path) -> Arms {
        Arms::parse(&nvv_cooked::files::read_to_string(dir.join("actors").join("arms.txt")).unwrap_or_default())
    }

    /// The gun actor `form_id` fights with, if it is hostile and has one.
    pub fn gun_of(&self, form_id: u32) -> Option<&NpcGun> {
        self.guns.get(&(*self.hostile.get(&form_id)?)?)
    }
}

/// The chance that a shot from `dist` away hits the player [hypothesis: the game rolls the
/// spread cone, widened by the shooter's skill, against the player's body; here: closer and
/// steadier hits more].
pub fn hit_chance(gun: &NpcGun, dist: f32) -> f32 {
    (0.6 - dist / gun.range * 0.4 - gun.spread * 0.05).clamp(0.1, 0.65)
}

/// A gunman's shot does this part of its gun's damage [hypothesis: the guns actors carry are
/// worn (their condition lowers the damage) and the player's armour takes some].
pub const NPC_DAMAGE: f32 = 0.75;

impl NpcGun {
    /// How it is held at a target `distance` away: up to the eye beyond its sight distance.
    pub fn sights_at(&self, distance: f32) -> Option<&Sights> {
        self.sights.as_ref().filter(|x| distance > x.from)
    }
}

#[cfg(test)]
mod sights_tests {
    use super::*;

    /// Sight Usage in the masters: 1.0 for most pistols (512 units), 0.1 for the varmint rifle.
    #[test]
    fn a_gun_goes_up_to_the_eye_past_its_sight_distance() {
        let sights = Sights { from: SIGHTS_DISTANCE * 0.5, aim: "up".into(), ..Default::default() };
        let gun = NpcGun { sights: Some(sights), ..Default::default() };
        assert!(gun.sights_at(200.0).is_none());
        assert!(gun.sights_at(256.0).is_none());
        assert_eq!(gun.sights_at(300.0).map(|s| s.aim.as_str()), Some("up"));
        assert!(NpcGun::default().sights_at(9000.0).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_guns_and_hostiles() {
        let a = Arms::parse("weapon 0008F21A abc.nvm 40 0.500 0.30 2000 255 2400 x.wav,y.wav\nhostile 000F36F2 0008F21A\nhostile 00012345 -\n");
        let g = a.gun_of(0x000F_36F2).expect("a gun");
        assert_eq!((g.damage, g.range, g.files.len()), (40.0, 2000.0, 2));
        assert!(a.hostile.contains_key(&0x0001_2345) && a.gun_of(0x0001_2345).is_none());
        assert!(hit_chance(g, 300.0) > hit_chance(g, 1800.0));
    }
}
