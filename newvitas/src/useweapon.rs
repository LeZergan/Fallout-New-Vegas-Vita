// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Actors told to use a weapon: a Use Weapon package and the UseWeapon function
//! (`fnv_game::use_weapon` keeps the use, `fnv_ai` walks the actor to its place and turns
//! it to its target). This carries it out: the shots or blows, their volleys and pauses,
//! what holds them, and their end [NVForever engine use_weapon.rs `shoot`, `swing`].

use fnv_combat::attack::{ClipTiming, Cycle, Event, Input, Phase, Timing};
use fnv_combat::data::WeaponStats;
use fnv_game::use_weapon::{After, WeaponType, WeaponUse, TARGET_HERE_RADIUS};
use fnv_game::Game;
use fnv_sim::FormId;
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};

/// A gun fires with its target this near straight ahead, a blow falls within the wider
/// [NVForever npc_combat `fire_facing`, use_weapon `USE_FACING`].
const SHOT_FACING: f32 = 3.0 * std::f32::consts::PI / 180.0;
const BLOW_FACING: f32 = 30.0 * std::f32::consts::PI / 180.0;
/// Seconds between blows over the weapon's attack speed, and until one lands without a
/// clip's own time [NVForever npc_combat `STRIKE_SECONDS`, attack_anims `DEFAULT_HIT`].
const STRIKE_SECONDS: f32 = 1.2;
const DEFAULT_HIT: f32 = 0.3;
/// A gun's cycle is kept this long for the actor's next use [NVForever `KEEP_IDLE`].
const KEEP_IDLE: f32 = 30.0;
/// Someone this near the line of fire is in it [NVForever combat_tactics].
const LINE_WIDTH: f32 = 40.0;

/// What an actor uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arm {
    Gun(FormId),
    /// A melee weapon, or the fists.
    Melee(Option<FormId>),
}

/// The actor and its target this frame.
#[derive(Clone, Copy)]
pub struct Stand {
    pub feet: Vec3,
    pub eyes: Vec3,
    /// Its heading, clockwise from north.
    pub heading: f32,
    pub target_feet: Vec3,
    pub aim: Vec3,
    /// Its weapon's reach, centre to centre (a blow).
    pub reach: f32,
    /// Seconds from a blow's start until it lands.
    pub contact: f32,
    /// Somebody else stands in its line of fire.
    pub blocked: bool,
}

/// What happened this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// A shot leaves the gun.
    Shot,
    /// A blow begins (its clip).
    Swing,
    /// A blow lands.
    Blow,
}

struct Shooter {
    seq: u64,
    arm: Arm,
    cycle: Option<Cycle>,
    pulled: bool,
    wait: f32,
    /// Seconds until the blow under way lands.
    lands: Option<f32>,
    /// Its last shot or blow is done; the use ends once the blow has landed.
    spent: bool,
    idle: f32,
    /// Seconds since its last attack (its clip).
    since: f32,
}

#[derive(Default)]
pub struct Shooters {
    by: HashMap<u32, Shooter>,
}

/// Whether a weapon is a gun: it fires a projectile and is not swung.
fn is_gun(ws: &WeaponStats) -> bool {
    ws.projectile.is_some() && !matches!(ws.anim_type.as_deref(), Some("Hand to Hand" | "Melee (1 Hand)" | "Melee (2 Hand)"))
}

fn is_kind(ws: &WeaponStats, ty: WeaponType) -> bool {
    match ty {
        WeaponType::Unarmed => ws.anim_type.as_deref() == Some("Hand to Hand"),
        WeaponType::Melee => matches!(ws.anim_type.as_deref(), Some("Melee (1 Hand)" | "Melee (2 Hand)")),
    }
}

/// The weapon `w` is carried out with: the one it names, else one of the kind its package
/// asks for (nothing without a melee weapon), else the one held, else the fists
/// [NVForever use_weapon `pick_arm`].
pub fn pick_arm(weapons: &BTreeMap<FormId, WeaponStats>, w: &WeaponUse, held: Option<FormId>, carried: &[FormId]) -> Option<Arm> {
    let arm = |f: FormId| weapons.get(&f).map(|ws| if is_gun(ws) { Arm::Gun(f) } else { Arm::Melee(Some(f)) });
    if let Some(a) = w.weapon.and_then(arm) {
        return Some(a);
    }
    let Some(ty) = w.weapon_type else { return Some(held.and_then(arm).unwrap_or(Arm::Melee(None))) };
    let of = held.into_iter().chain(carried.iter().copied()).find(|f| weapons.get(f).is_some_and(|ws| is_kind(ws, ty)));
    match (of, ty) {
        (Some(f), _) => Some(Arm::Melee(Some(f))),
        (None, WeaponType::Unarmed) => Some(Arm::Melee(None)),
        (None, WeaponType::Melee) => None,
    }
}

/// Whether `other` stands in the line from `from` to `to`.
pub fn in_line(from: Vec3, to: Vec3, other: Vec3) -> bool {
    let d = (to - from).truncate();
    let len = d.length();
    if len < 1.0 {
        return false;
    }
    let (u, rel) = (d / len, (other - from).truncate());
    let along = rel.dot(u);
    along > LINE_WIDTH && along < len - LINE_WIDTH && rel.perp_dot(u).abs() < LINE_WIDTH && (other.z - (from.z + (to.z - from.z) * along / len)).abs() < 80.0
}

impl Shooters {
    /// Carry `w`, `me`'s use, on by `dt` with `arm`. `stats`: the weapon's (none: fists).
    /// The caller has checked that it is in place and its target there.
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, g: &mut Game, tuning: &fnv_combat::CombatTuning, me: FormId, w: &WeaponUse, arm: Arm, stats: Option<&WeaponStats>, at: &Stand, dt: f32, roll: &mut dyn FnMut() -> f32) -> Vec<Act> {
        let mut acts = Vec::new();
        let s = self.by.entry(me.0).or_insert_with(|| Shooter { seq: 0, arm, cycle: None, pulled: false, wait: 0.0, lands: None, spent: false, idle: 0.0, since: f32::MAX });
        if s.arm != arm {
            (s.arm, s.cycle, s.wait) = (arm, None, 0.0);
        }
        if s.seq != w.seq {
            // Another use: the gun's cycle goes on [NVForever `next_use`].
            (s.seq, s.lands, s.spent) = (w.seq, None, false);
        }
        (s.idle, s.wait, s.since) = (0.0, (s.wait - dt).max(0.0), s.since + dt);
        let restrained = g.extra.get(&me).is_some_and(|e| e.restrained);
        let away = w.target_here.and_then(|r| fnv_ai::goal::place_of_ref(g, r)).is_some_and(|p| Vec3::from(p.pos).truncate().distance(at.target_feet.truncate()) > TARGET_HERE_RADIUS);
        let held = restrained || away || (w.hold_fire_when_blocked && at.blocked);
        let to = (at.target_feet - at.feet).truncate();
        let off = if to.length() < 1.0 {
            0.0
        } else {
            ((to.x.atan2(to.y) - at.heading + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI).abs()
        };
        match (arm, stats) {
            (Arm::Gun(_), Some(ws)) => {
                let cycle = s.cycle.get_or_insert_with(|| Cycle::new(ws, Timing::of(ws, &ClipTiming::default(), tuning), false, ws.clip_size.max(1)));
                let arc = ws.aim_arc.to_radians().max(SHOT_FACING);
                let trigger = !held && !s.spent && off <= arc && !cycle.reloading() && s.wait <= 0.0 && (ws.automatic || !s.pulled);
                s.pulled = trigger;
                let empty = cycle.magazine < cycle.ammo_use && cycle.regen.is_none();
                let reload = empty && !cycle.reloading();
                let mult = g.combat_style(me).as_deref().map_or((1.0, 1.0), |st| st.semi_auto_delay_mult);
                for e in cycle.step(tuning, Input { trigger, reload, dt, carried: u32::MAX / 2 }) {
                    match e {
                        Event::Fired { .. } => {
                            acts.push(Act::Shot);
                            s.since = 0.0;
                            let delay = if ws.automatic {
                                0.0
                            } else {
                                let (lo, hi) = (ws.semi_auto_fire_delay[0] * mult.0, ws.semi_auto_fire_delay[1] * mult.1);
                                (lo + (hi - lo).max(0.0) * roll()).max(0.0)
                            };
                            let Some(u) = g.weapon_uses.get_mut(&me) else { break };
                            match u.shot(roll()) {
                                After::More => s.wait = delay,
                                After::Pause(p) => (s.wait, s.pulled) = (p.max(delay), true),
                                After::Done => (s.wait, s.spent) = (delay, true),
                            }
                            if s.spent {
                                g.end_weapon_use(me);
                                break;
                            }
                        }
                        Event::ReloadStarted if w.crouch_to_reload => {
                            if let Some(u) = g.weapon_uses.get_mut(&me) {
                                u.crouched = true;
                            }
                        }
                        Event::Reloaded { .. } => {
                            if let Some(u) = g.weapon_uses.get_mut(&me) {
                                u.crouched = false;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                // The AI closes in by this: it stops within the first, sets off again
                // beyond the second.
                if let Some(u) = g.weapon_uses.get_mut(&me) {
                    u.reach = Some([at.reach * 0.8, at.reach]);
                }
                let near = to.length() <= at.reach && (at.feet.z - at.target_feet.z).abs() < 128.0;
                if let Some(t) = s.lands.as_mut() {
                    *t -= dt;
                    if *t <= 0.0 {
                        s.lands = None;
                        if near || w.always_hit {
                            acts.push(Act::Blow);
                        }
                    }
                }
                if s.spent && s.lands.is_none() {
                    g.end_weapon_use(me);
                } else if !held && !s.spent && s.lands.is_none() && s.wait <= 0.0 && near && off <= BLOW_FACING {
                    acts.push(Act::Swing);
                    s.since = 0.0;
                    s.lands = Some(at.contact.max(0.01));
                    s.wait = STRIKE_SECONDS / stats.map_or(1.0, |ws| ws.attack_mult.max(0.25));
                    if let Some(u) = g.weapon_uses.get_mut(&me) {
                        match u.shot(roll()) {
                            After::More => {}
                            After::Pause(p) => s.wait = s.wait.max(p),
                            After::Done => s.spent = true,
                        }
                    }
                }
            }
        }
        acts
    }

    /// Whether `me`'s use `seq` has begun its last blow, which has yet to land.
    pub fn landing(&self, me: u32, seq: u64) -> bool {
        self.by.get(&me).is_some_and(|s| s.seq == seq && s.lands.is_some())
    }

    /// Seconds since `me`'s last shot or blow began, and whether it reloads.
    pub fn pose(&self, me: u32) -> Option<(f32, bool)> {
        self.by.get(&me).map(|s| (s.since, s.cycle.as_ref().is_some_and(Cycle::reloading)))
    }

    /// The actors not in `still` rest; their guns' cycles are let go after a while.
    pub fn rest(&mut self, still: &[u32], tuning: &fnv_combat::CombatTuning, dt: f32) {
        self.by.retain(|r, s| {
            if still.contains(r) {
                return true;
            }
            (s.idle, s.wait, s.lands, s.pulled) = (s.idle + dt, (s.wait - dt).max(0.0), None, false);
            if let Some(c) = s.cycle.as_mut().filter(|c| !matches!(c.phase, Phase::Ready)) {
                let _ = c.step(tuning, Input { trigger: false, reload: false, dt, carried: u32::MAX / 2 });
            }
            s.idle < KEEP_IDLE
        });
    }
}

/// Seconds until a blow with the weapon lands: its clip's contact, else the usual.
pub fn contact(attack: Option<&nvv_game::arms::TimedAttack>) -> f32 {
    attack.map_or(DEFAULT_HIT, |a| a.contact)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weapon(anim: &str, projectile: bool) -> WeaponStats {
        WeaponStats { anim_type: Some(anim.into()), projectile: projectile.then_some(FormId(9)), ..Default::default() }
    }

    #[test]
    fn a_use_takes_the_weapon_it_names_or_the_kind_it_asks_for() {
        let (gun, knife, fist) = (FormId(1), FormId(2), FormId(3));
        let all: BTreeMap<_, _> = [(gun, weapon("Pistol - Ballistic (1 Hand)", true)), (knife, weapon("Melee (1 Hand)", false)), (fist, weapon("Hand to Hand", false))].into();
        let mut w = WeaponUse::of_script(Some(gun), None, FormId(0x14), 3, true, true, false, false, None);
        assert_eq!(pick_arm(&all, &w, Some(knife), &[]), Some(Arm::Gun(gun)));
        w.weapon = None;
        assert_eq!(pick_arm(&all, &w, Some(gun), &[knife]), Some(Arm::Gun(gun)));
        assert_eq!(pick_arm(&all, &w, None, &[]), Some(Arm::Melee(None)));
        w.weapon_type = Some(WeaponType::Melee);
        assert_eq!(pick_arm(&all, &w, Some(gun), &[knife]), Some(Arm::Melee(Some(knife))));
        assert_eq!(pick_arm(&all, &w, Some(gun), &[]), None);
        w.weapon_type = Some(WeaponType::Unarmed);
        assert_eq!(pick_arm(&all, &w, Some(gun), &[knife]), Some(Arm::Melee(None)));
    }

    #[test]
    fn only_somebody_between_the_two_blocks_the_line() {
        let (a, b) = (Vec3::new(0.0, 0.0, 100.0), Vec3::new(0.0, 1000.0, 100.0));
        assert!(in_line(a, b, Vec3::new(20.0, 500.0, 60.0)));
        assert!(!in_line(a, b, Vec3::new(90.0, 500.0, 60.0)));
        assert!(!in_line(a, b, Vec3::new(0.0, 1100.0, 60.0)));
        assert!(!in_line(a, b, Vec3::new(0.0, -200.0, 60.0)));
        assert!(!in_line(a, b, Vec3::new(0.0, 500.0, 400.0)));
    }
}
