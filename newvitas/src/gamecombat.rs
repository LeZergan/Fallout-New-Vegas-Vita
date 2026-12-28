//! The game's combat rules on the Vita: NVForever's `fnv_combat` formulas (the weapon damage
//! formula with skill and condition, criticals from Luck, sneak attacks, DT and DR of the
//! armour worn, the body part's multiplier, the perks' entry points, the gun spread) on the
//! load order's own settings and records, cooked on the PC by `nvv-actors --weapons` into
//! `combat/`: `rules.json` (NVForever's `Rules` from the game settings and its
//! `CombatTuning`), `weapons.jsonl`, `armor.jsonl`, `ammo.jsonl` (`<id> <json>` a line).
//!
//! What it stands on [as NVForever's engine, engine/nvf-play/src/combat.rs]: the attacker's
//! skill, Strength and Luck and its critical chance actor value, the target's armour from
//! its equipment (the player's equipped items) at its condition plus its own Damage
//! Threshold (76) and Damage Resistance (18), and the perk entries of the player and its
//! teammates. Read on a thread at boot; until it is in, the old rules stand.

use crate::gamelayer::GameLayer;
pub use crate::hitrules::*;
use fnv_combat::damage;
use fnv_combat::data::{AmmoEffect, WeaponStats};
use fnv_game::Game;
use fnv_sim::FormId;
use std::path::Path;
use std::sync::OnceLock;

static DATA: OnceLock<Option<CombatData>> = OnceLock::new();


/// Where the detection calls' time went this frame, in µs, by part ([`DETECT_PARTS`]):
/// the world logs it when the frame's detection was slow, and clears it.
pub static DETECT_US: [std::sync::atomic::AtomicU32; 12] = [const { std::sync::atomic::AtomicU32::new(0) }; 12];
pub const DETECT_PARTS: [&str; 12] =
    ["setup", "detect", "threat", "forget/unmeasured", "crime", "hits", "allies", "settle", "alarms", "out", "rays", "gather"];
/// [`DETECT_PARTS`] as the stats line names them.
pub const DETECT_NAMES: [&str; 12] =
    ["det.setup", "det.detect", "det.threat", "det.forget", "det.crime", "det.hits", "det.allies", "det.settle", "det.alarms", "det.out", "det.rays", "det.gather"];

/// Adds the time since `since` to part `k` of [`DETECT_US`]; back: now.
pub fn detect_us(k: usize, since: u64) -> u64 {
    let now = crate::now_us();
    DETECT_US[k].fetch_add(now.saturating_sub(since) as u32, std::sync::atomic::Ordering::Relaxed);
    now
}

#[path = "npcsense.rs"]
pub(crate) mod npcsense;
pub use npcsense::{FightScan, PlayerSense, Seen};

/// Settles a detection round ([`npcsense::settle_round`]), on whichever thread has the game.
pub fn settle(g: &mut fnv_game::Game<'static>, people: &[Seen], hits: &[(u32, u32, [f32; 3])], checks: &mut FleeChecks, log: &mut Vec<String>) -> Vec<(u32, u32, bool)> {
    let mut t = crate::now_us();
    npcsense::settle_round(data(), g, people, hits, checks, log, &mut |k| t = detect_us(k, t))
}

/// What it costs a frame at most, but for the step it is in, µs: more with more people, so that a
/// round of a big fight is over before the next; a few on a street wait a frame longer (the
/// Strip's late frames were those with two of its steps in them, the Vita, 2026-12-28).
fn settle_us(people: usize) -> u64 {
    (1_500 + 100 * people as u64).min(4_000)
}

/// As much of a round's settling as a frame has room for; true once it is done.
pub fn settle_some(g: &mut fnv_game::Game<'static>, s: &mut crate::rulesaside::Settle) -> bool {
    let from = crate::now_us();
    let mut t = from;
    npcsense::settle_some(data(), g, &s.people, &s.hits, &mut s.checks, &mut s.log, &mut |k| t = detect_us(k, t), &mut s.at, &mut s.found, &|| crate::now_us() - from > settle_us(s.people.len()))
}

/// Reads `combat/` under the cooked folder on a thread of its own.
pub fn start_loading(cooked: &Path) {
    // Once in a process: they are kept.
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let dir = cooked.join("combat");
    let _ = std::thread::Builder::new().name("nv_combat".into()).stack_size(512 * 1024).spawn(move || {
        crate::cpu::pin_current_thread(1);
        let t = crate::now_us();
        let d = CombatData::load(&dir).map(|(d, stale)| {
            for s in &stale {
                crate::warn!("Combat rules: cooked before this build: {s} (re-cook: nvv-cooker --only weapons)");
            }
            d
        });
        match &d {
            Ok(d) => crate::info!("Combat rules: {} weapons, {} armour, {} ammunition in {:.0} ms", d.forms.weapons.len(), d.forms.armor.len(), d.forms.ammo.len(), (crate::now_us() - t) as f32 / 1000.0),
            Err(e) => crate::warn!("Combat rules: {e} (nvv-actors --weapons); the old rules stand"),
        }
        let _ = DATA.set(d.ok());
    });
}

/// The rules once they are read.
/// The magic a hit carries, put on before its damage so a killing hit leaves only what
/// outlasts a death [NVForever hit-effects.md §1, §4; engine `hit_effects`]: the weapon's
/// object effect (the Shishkebab's and the flamer's Burning), the attacker's unarmed effect
/// for a blow with the Fists, and the poison on the player's weapon (`weapon_poison`).
/// Those with an area reach the actors around the one hit (Lanius's blade, the
/// Holorifle, Meanie).
pub fn hit_magic(g: &mut Game, attacker: FormId, weapon: Option<FormId>, target: FormId) {
    if g.is_dead(target) {
        return;
    }
    let me = Some(attacker);
    let mut items: Vec<FormId> = Vec::new();
    if let Some(w) = weapon {
        let authored = data().and_then(|d| d.forms.weapons.get(&w)).and_then(|s| s.enchantment);
        let effect = match g.object_effect_override(w) {
            Some(set) => set,
            None => authored.or_else(|| g.object_effect(w)),
        };
        if let Some(e) = effect {
            items.push(e);
        }
    }
    if weapon.is_none_or(|w| w.0 == nvv_game::weapon::FISTS_ID) {
        if let Some((e, needs)) = g.unarmed_effect(attacker) {
            // An ordinary blow: an effect for "Any" or an ordinary group, not a power attack's.
            if needs.is_none_or(|n| n.eq_ignore_ascii_case("Any") || !n.to_ascii_lowercase().ends_with("power")) {
                items.push(e);
            }
        }
    }
    if attacker == FormId::PLAYER_REF {
        if let Some(p) = weapon.and_then(|w| g.take_poison_hit(w)) {
            crate::info!("Hit effect: the player's blow carries {}", g.data.name(p));
            items.push(p);
        }
    }
    for &item in &items {
        let applied = g.apply_hit_effect(target, item, me);
        if applied.iter().any(|a| !a.extended) {
            crate::info!("Hit effect: {} on {} by {} ({} effect(s))", g.data.name(item), g.data.name(target), g.data.name(attacker), applied.len());
        }
    }
    for &item in &items {
        let reached = g.spread_area(target, item, me, true);
        if !reached.is_empty() {
            crate::info!("Area effect: {} reaches {} actor(s) around {}", g.data.name(item), reached.len(), g.data.name(target));
        }
    }
}

/// A weapon's critical effect (WEAP CRDT) on the one a critical hit struck, after the
/// hit's damage: with On Death only when it killed (the energy weapons' disintegration
/// into an ash or goo pile, whose script runs `AttachAshPile`) [NVForever ash-piles.md §1].
fn crit_magic(g: &mut Game, weapon: &WeaponStats, attacker: FormId, target: FormId, died: bool) {
    let Some(spell) = weapon.crit_effect else { return };
    if let fnv_game::ash_piles::CritEffect::Applied(ids) = g.apply_crit_effect(target, spell, weapon.crit_on_death, died, Some(attacker)) {
        crate::info!("Critical effect: {} on {}{}: {} effect(s)", g.data.name(spell), g.data.name(target), if weapon.crit_on_death { " (on death)" } else { "" }, ids.len());
    }
}

/// Whether they have been read, or found missing: nothing more comes.
pub fn data_settled() -> bool {
    DATA.get().is_some()
}

pub fn data() -> Option<&'static CombatData> {
    DATA.get()?.as_ref()
}

/// What a fall did to the player ([`GameLayer::player_fell`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FallHit {
    pub damage: f32,
    /// The left and the right leg hurt.
    pub legs: [bool; 2],
    /// The hard landing's sound: `FSTLandHardHeavy` (else `FSTLandHardLight`).
    pub heavy: bool,
}

/// SOUN `FSTLandHardHeavy` and `FSTLandHardLight` [NVForever falls.rs: FalloutNV.esm
/// 0x0005A725 and 0x0005A724].
pub const HARD_LANDING_SOUNDS: [u32; 2] = [0x0005_A725, 0x0005_A724];

/// The player's current movement, encumbrance, and crippled-limb state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerMobility {
    pub move_mult: f32,
    pub overencumbered: bool,
    pub left_arm_crippled: bool,
    pub right_arm_crippled: bool,
    pub head_crippled: bool,
    /// A leg crippled (and IgnoreCrippledLimbs not set): the body limps in third person.
    pub leg_crippled: bool,
    /// Head, torso, left arm, right arm, left leg, right leg crippled (the HUD's picture).
    pub limbs: [bool; 6],
}

impl Default for PlayerMobility {
    fn default() -> Self {
        Self {
            move_mult: 1.0,
            overencumbered: false,
            left_arm_crippled: false,
            right_arm_crippled: false,
            head_crippled: false,
            leg_crippled: false,
            limbs: [false; 6],
        }
    }
}

/// An unarmed special move a power attack (or the counter) is: its name, the effect its
/// blow puts on the target (the DOBJ's), and whether it knocks the target back.
#[derive(Clone, Copy, Debug)]
pub struct SpecialMove {
    pub name: &'static str,
    pub spell: Option<u32>,
    pub knock_back: bool,
}

/// Scribe Counter's window: a blow begun this long after the player's block stopped one
/// is the counter [NVForever COUNTER_WINDOW, design: "quick counter-attack after Block"].
pub const COUNTER_WINDOW: f32 = 1.0;

/// The picture of the corner's lines on worn gear (emotion 2, sad).
pub const GEAR_ICON: &str = r"Interface\Icons\Message Icons\glow_message_vaultboy_sad.dds";

/// The player's gear says so as its condition falls under a quarter, and the weapon as it
/// breaks (Actor::DamageEquipment @fnv 0x00891360, fallout/ai/actor.cpp).
pub fn gear_note(g: &mut fnv_game::Game, wear: &fnv_combat::condition::Wear, weapon: bool) {
    use crate::gamewords::word;
    let mut lines = Vec::new();
    if wear.before >= 0.25 && wear.after < 0.25 {
        lines.push(if weapon { word(g, "sWeaponLowCond", "Your weapon condition is dangerously low.") } else { word(g, "sArmorLowCond", "Your armor condition is dangerously low.") });
    }
    if weapon && wear.broke {
        lines.push(word(g, "sWeaponBreak", "Your weapon has broken."));
    }
    for text in lines {
        g.emit(fnv_game::trace::EventKind::NoteShown { text, icon: Some(GEAR_ICON.into()), seconds: 4.0 });
    }
}

/// Whether `weapon` is fired with the Energy Weapons skill.
fn energy(cd: &CombatData, weapon: u32) -> bool {
    cd.forms.weapons.get(&FormId(weapon)).and_then(|w| w.skill.as_deref()).is_some_and(|s| s.eq_ignore_ascii_case("Energy Weapons") || s.eq_ignore_ascii_case("EnergyWeapons"))
}

impl GameLayer {
    /// The player fired `weapon` (loaded with `loaded`, spending ammo when `spent_ammo`):
    /// its OnFire script runs, any spent casing / drained cell rolls (`ammo.consumed`), and
    /// it wears by the modded weapon's health and loaded ammo's Condition Mod effects in the
    /// game's inventory. `Some((condition after, broke))` when it wore.
    pub fn player_fired(&mut self, weapon: u32, loaded: Option<u32>, spent_ammo: bool, casing_roll: f32) -> Option<(f32, bool)> {
        let cd = data()?;
        let base_w = cd.forms.weapons.get(&FormId(weapon))?;
        let mods = self.weapon_mods_on(weapon);
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(weapon);
        g.weapon_fired(FormId::PLAYER_REF, id);
        let w = base_w.modded(mods);
        let chain = cd.forms.chain_with(id, &w, loaded.map(FormId));
        if spent_ammo {
            if let Some((casing, pct)) = chain.ammo.and_then(|a| cd.forms.ammo.get(&a)).and_then(|a| a.consumed).filter(|(i, p)| i.0 != 0 && *p > 0.0) {
                let (eff_pct, _) = g.entry_point_with(FormId::PLAYER_REF, fnv_game::perks::MODIFY_CHANCE_FOR_AMMO_ITEM, &[Some(id)], pct as f64);
                if casing_roll * 100.0 < eff_pct as f32 {
                    let _ = g.world.add_item(FormId::PLAYER_REF, casing, 1);
                }
            }
        }
        if w.embedded {
            return None;
        }
        let effects: Vec<&AmmoEffect> = chain.ammo_effects.iter().filter_map(|e| cd.forms.ammo_effects.get(e)).collect();
        let mut points = fnv_combat::condition::weapon_wear(&cd.rules, &w, &effects) as f64;
        for (_, op) in g.entry_ops(FormId::PLAYER_REF, fnv_game::perks::MODIFY_ITEM_DAMAGE, &[Some(id)], None) {
            points = op.apply(points);
        }
        let health = w.health.max(0);
        let inv = g.world.inventory_mut(FormId::PLAYER_REF).ok()?;
        let wear = fnv_combat::condition::wear_item(inv, id, points.max(0.0) as f32, health)?;
        gear_note(g, &wear, true);
        Some((wear.after, wear.broke))
    }

    /// The condition (0..1) of the weapon the player holds, `weapon`, as NVForever's
    /// inventory keeps it (the HUD's CND bar).
    pub fn weapon_condition(&mut self, weapon: u32) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let inv = g.world.inventory_mut(FormId::PLAYER_REF).ok()?;
        inv.condition_in_use(FormId(weapon)).map(|c| c.clamp(0.0, 1.0))
    }

    /// The weapon stats of `weapon`, when the rules are in.
    pub fn weapon_stats(&self, weapon: u32) -> Option<&'static WeaponStats> {
        data()?.forms.weapons.get(&FormId(weapon))
    }

    /// Actor `r`'s combat style's Semi-Auto Firing Delay multipliers (min, max): they scale
    /// the pause after a semi-automatic shot and between bursts [NVForever `npc_combat`].
    pub fn semi_auto_delay_mult(&self, r: u32) -> (f32, f32) {
        let GameLayer::Running(g, ..) = self else { return (1.0, 1.0) };
        crate::hitrules::semi_auto_delay_mult(g, r)
    }

    /// How far actor `r` flees from the player before it cowers: the game's flee distance
    /// for an interior or the exterior [NVForever `fnv_ai::goal::flee_distance`].
    pub fn flee_distance(&self, r: u32) -> f32 {
        let GameLayer::Running(g, ..) = self else { return nvv_game::combat::FLEE_DISTANCE };
        fnv_ai::goal::flee_distance(g, FormId(r))
    }

    /// How actor `r`'s combat style keeps its range and uses cover.
    pub fn combat_tactics(&self, r: u32) -> nvv_game::tactics::Style {
        let GameLayer::Running(g, ..) = self else { return Default::default() };
        crate::hitrules::combat_tactics(g, r)
    }

    /// How actor `r`'s combat style times its blows with `weapon` (None: its body).
    pub fn melee_style(&mut self, r: u32, weapon: Option<u32>) -> nvv_game::tactics::MeleeStyle {
        let GameLayer::Running(g, ..) = self else { return Default::default() };
        crate::hitrules::melee_style(data(), g, r, weapon)
    }

    /// Weapon `weapon`'s ranges, its projectile's and its explosion's.
    pub fn weapon_reach(&self, weapon: u32) -> nvv_game::tactics::Reach {
        data().map_or_else(Default::default, |cd| crate::hitrules::weapon_reach(cd, weapon))
    }

    pub fn vats_attack_cost(&mut self, weapon: u32, base: f32) -> f32 {
        use fnv_combat::damage::PerkHooks;
        let Some(g) = self.game_mut() else { return base };
        let point = fnv_game::perks::ACTION_POINT_COST;
        let ops = entry_ops(g, FormId::PLAYER_REF, &[point], &[Some(FormId(weapon))], None);
        ops.entry(point, base).max(0.0)
    }

    /// Whether `weapon` is fought with the Unarmed skill (the Fists, a glove, a knuckle).
    pub fn is_unarmed(&self, weapon: u32) -> bool {
        crate::hitrules::is_unarmed(data(), weapon)
    }

    /// The unarmed special move a power attack in `dir` is, when the player has its perk
    /// [NVForever perk-entry-points.md §11.2: Legion Assault 61 forward, Ranger Takedown 62
    /// back, Khan Trick 65 and 66 left and right; the DOBJ's effect of each direction].
    pub fn special_move(&mut self, dir: fnv_combat::melee::PowerDir) -> Option<SpecialMove> {
        use fnv_combat::melee::PowerDir;
        use fnv_game::data::DefaultObject as D;
        use fnv_game::perks as p;
        let (point, slot, name) = match dir {
            PowerDir::Forward => (p::HAS_UNARMED_FORWARD_POWER_ATTACK, D::UnarmedForwardPa, "Legion Assault"),
            PowerDir::Back => (p::HAS_UNARMED_BACK_POWER_ATTACK, D::UnarmedBackwardPa, "Ranger Takedown"),
            PowerDir::Left => (p::HAS_UNARMED_LEFT_POWER_ATTACK, D::UnarmedLeftPa, "Khan Trick"),
            PowerDir::Right => (p::HAS_UNARMED_RIGHT_POWER_ATTACK, D::UnarmedRightPa, "Khan Trick"),
            PowerDir::Stand => return None,
        };
        let g = self.game_mut()?;
        g.player_has_entry(point).then(|| SpecialMove { name, spell: g.data.default_object(slot).map(|f| f.0), knock_back: dir == PowerDir::Forward })
    }

    /// Scribe Counter, when the player has it (entry 64; the DOBJ's counter effect).
    pub fn scribe_counter(&mut self) -> Option<SpecialMove> {
        let g = self.game_mut()?;
        g.player_has_entry(fnv_game::perks::HAS_UNARMED_COUNTER_ATTACK)
            .then(|| SpecialMove { name: "Scribe Counter", spell: g.data.default_object(fnv_game::data::DefaultObject::UnarmedCounterPa).map(|f| f.0), knock_back: false })
    }

    /// A special move's blow landed on `target`: its effect goes on with it (Ranger
    /// Takedown's knockdown spell, Khan Trick's head cripple) and Legion Assault knocks it
    /// back [NVForever perk-entry-points.md §11.2].
    pub fn special_move_lands(&mut self, mv: SpecialMove, target: u32) {
        let Some(g) = self.game_mut() else { return };
        let t = FormId(target);
        if g.is_dead(t) {
            return;
        }
        if let Some(s) = mv.spell {
            if !g.apply_hit_effect(t, FormId(s), Some(FormId::PLAYER_REF)).is_empty() {
                crate::info!("combat: {}: {} on {}", mv.name, g.data.name(FormId(s)), g.data.name(t));
            }
        }
        if mv.knock_back {
            let down = g.knock_down(t, Some(FormId::PLAYER_REF), [0.0, 0.0, 0.0]);
            crate::info!("combat: {} {}", mv.name, if down { format!("knocks {} down", g.data.name(t)) } else { format!("cannot knock {} down", g.data.name(t)) });
        }
    }

    /// The Knockdown Chance perks of the player's blow with `weapon` on `target` (Super
    /// Slam 0.15 / 0.30, Elijah's Last Words 0.25; NVForever perk-entry-points.md §11.1),
    /// rolled once on a blow that did not kill.
    pub fn perk_knockdown(&mut self, weapon: u32, target: u32, roll: f32) {
        use fnv_combat::damage::PerkHooks;
        let Some(g) = self.game_mut() else { return };
        let t = FormId(target);
        if g.is_dead(t) {
            return;
        }
        let point = fnv_game::perks::KNOCKDOWN_CHANCE;
        let chance = entry_ops(g, FormId::PLAYER_REF, &[point], &[Some(FormId(weapon))], None).entry(point, 0.0);
        if chance <= 0.0 {
            return;
        }
        if roll >= chance {
            crate::info!("combat: Knockdown Chance {chance:.2}: rolled {roll:.2}, {} stays up", g.data.name(t));
        } else if g.knock_down(t, Some(FormId::PLAYER_REF), [0.0, 0.0, 0.0]) {
            crate::info!("combat: Knockdown Chance {chance:.2} (rolled {roll:.2}) knocks {} down", g.data.name(t));
        }
    }

    /// The player's `weapon` stats with its currently attached mods applied.
    pub fn modded_weapon_stats(&self, weapon: u32) -> Option<WeaponStats> {
        let base = data()?.forms.weapons.get(&FormId(weapon))?;
        Some(base.modded(self.weapon_mods_on(weapon)))
    }

    /// Whether a Silence or Suppressor mod is attached to the player's `weapon`.
    pub fn silence_mod_on(&self, weapon: u32) -> bool {
        data().and_then(|d| d.forms.weapons.get(&FormId(weapon))).is_some_and(|w| w.sound_mod_on(self.weapon_mods_on(weapon)))
    }

    /// Whether `weapon` has an active scope (Has Scope, or Scope from Mod + Increase Zoom)
    /// and whether that scope provides Night Vision (`(scoped, night_vision)`).
    pub fn is_scoped_weapon(&self, weapon: u32) -> (bool, bool) {
        let Some(w) = self.modded_weapon_stats(weapon) else {
            return (false, false);
        };
        let scoped = w.has_flag("Has Scope") && (!w.has_flag("Scope from Mod") || w.zoom_mod_on);
        let nv = scoped && w.has_flag("Scope has NightVision");
        (scoped, nv)
    }

    /// Whether 1st-person true iron sights animations should play (false when `"Don't Use 1st Person IS Animations"` is set).
    pub fn allows_iron_sights_anim(&self, weapon: u32) -> bool {
        self.modded_weapon_stats(weapon).is_none_or(|w| !w.has_flag("Don't Use 1st Person IS Animations"))
    }

    /// How many projectiles a shot of `weapon` (modded + `loaded` ammo override) spawns.
    pub fn shot_pellets(&self, weapon: u32, loaded: Option<u32>) -> u32 {
        let Some(cd) = data() else { return 1 };
        let Some(w) = self.modded_weapon_stats(weapon) else { return 1 };
        cd.forms.chain_with(FormId(weapon), &w, loaded.map(FormId)).projectiles_per_shot.clamp(1, 16)
    }

    /// The player's reload speed multiplier from Agility and `RELOAD_SPEED` perks (`Rapid Reload`).
    pub fn player_reload_rate(&mut self, weapon: u32) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 1.0 };
        let agility = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::AGILITY) as f32;
        let base = fnv_combat::attack::reload_rate(agility);
        let (rate, _) = g.entry_point_with(FormId::PLAYER_REF, fnv_game::perks::RELOAD_SPEED, &[Some(FormId(weapon))], base as f64);
        let rate = rate as f32;
        if rate.is_finite() && rate > 0.0 { rate.clamp(0.25, 4.0) } else { 1.0 }
    }

    /// How much faster the player draws and holsters `weapon` (`EQUIP_SPEED` perks, Quick
    /// Draw) [NVForever nvf-play combat.rs; perk-entry-points.md §10].
    pub fn player_equip_rate(&mut self, weapon: u32) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 1.0 };
        let (rate, _) = g.entry_point_with(FormId::PLAYER_REF, fnv_game::perks::EQUIP_SPEED, &[Some(FormId(weapon))], 1.0);
        let rate = rate as f32;
        if rate.is_finite() && rate > 0.0 { rate.clamp(0.25, 4.0) } else { 1.0 }
    }

    /// Explosion radius `radius` as `by`'s perks make it (`ADJUST_EXPLOSION_RADIUS`: Splash
    /// Damage) for its `weapon`'s blast [NVForever nvf-play combat.rs; perk-entry-points.md §8].
    pub fn blast_radius(&mut self, by: u32, weapon: u32, radius: f32) -> f32 {
        let GameLayer::Running(g, ..) = self else { return radius };
        let (r, _) = g.entry_point_with(FormId(by), fnv_game::perks::ADJUST_EXPLOSION_RADIUS, &[Some(FormId(weapon))], radius as f64);
        (r as f32).max(0.0)
    }

    /// The player's attack speed multiplier from `MODIFY_ATTACK_SPEED` perks (`Fast Shot`, `Slayer`, etc.).
    pub fn player_attack_rate(&mut self, weapon: u32) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 1.0 };
        let (rate, _) = g.entry_point_with(FormId::PLAYER_REF, fnv_game::perks::MODIFY_ATTACK_SPEED, &[Some(FormId(weapon))], 1.0);
        let rate = rate as f32;
        if rate.is_finite() && rate > 0.0 { rate.clamp(0.25, 4.0) } else { 1.0 }
    }

    /// Current condition (0..1) of `weapon` in the player's inventory, or `None` if unbreakable / not running.
    pub fn player_weapon_condition(&self, weapon: u32) -> Option<f32> {
        let w = self.modded_weapon_stats(weapon)?;
        if w.embedded || w.health <= 0 {
            return None;
        }
        let GameLayer::Running(g, ..) = self else { return None };
        let inv = g.world.peek(FormId::PLAYER_REF)?.inventory.as_ref()?;
        inv.condition_in_use(FormId(weapon)).map(|c| c.clamp(0.0, 1.0))
    }

    /// One hit of `attacker`'s `weapon` (one of `projectiles` from its shot) on `target`'s
    /// part (`part_mult` its BPTD damage multiplier, `part` its name), by the game's
    /// rules, dealt through NVForever (its health, death, XP, limb condition). `roll` is
    /// the critical's, uniform in [0, 1); `sneak` a sneak attack; `in_vats` adds VATS'
    /// critical bonus. None without the rules or the weapon's stats (the caller keeps its
    /// own count then).
    #[allow(clippy::too_many_arguments)]
    pub fn rules_hit(&mut self, attacker_ref: u32, weapon: u32, ammo: Option<u32>, target: u32, part: &str, part_mult: f32, projectiles: u32, sneak: bool, in_vats: bool, roll: f32, unaware: bool, scale: f32) -> Option<HitResultView> {
        self.rules_hit_inner(attacker_ref, weapon, ammo, target, part, part_mult, projectiles, sneak, in_vats, roll, unaware, scale, false, false, false)
            .map(|(v, _, _)| v)
    }

    /// A gunman's pellet on the player at `part`; `by` keeps the shooter's side of the
    /// formula for the shot's other pellets (`hitrules::volley_hit`).
    #[allow(clippy::too_many_arguments)]
    pub fn rules_pellet_on_player(&mut self, attacker_ref: u32, weapon: u32, part: &str, part_mult: f32, projectiles: u32, roll: f32, scale: f32, by: &mut Option<fnv_combat::damage::Attacker>) -> Option<HitResultView> {
        self.rules_hit_by(attacker_ref, weapon, None, 0x14, part, part_mult, projectiles, false, false, roll, false, scale, false, false, false, by).map(|(v, _, _)| v)
    }

    /// A pellet of the player's shot at `target`, as [`Self::rules_hit`]; `by` as for
    /// [`Self::rules_pellet_on_player`].
    #[allow(clippy::too_many_arguments)]
    pub fn rules_pellet_of_player(&mut self, weapon: u32, ammo: Option<u32>, target: u32, part: &str, part_mult: f32, projectiles: u32, sneak: bool, in_vats: bool, roll: f32, unaware: bool, scale: f32, by: &mut Option<fnv_combat::damage::Attacker>) -> Option<HitResultView> {
        self.rules_hit_by(0x14, weapon, ammo, target, part, part_mult, projectiles, sneak, in_vats, roll, unaware, scale, false, false, false, by).map(|(v, _, _)| v)
    }

    /// Close-quarters NPC weapon strike against the player, applying active block mitigation
    /// when `blocking && from_front`. Returns `(hit_view, blocked, staggered)`.
    #[allow(clippy::too_many_arguments)]
    /// The player's melee blow on `target`, which holds a block: mitigated as the player's
    /// own block mitigates a blow when it comes `from_front` (`incoming_block_outcome`).
    #[allow(clippy::too_many_arguments)]
    pub fn rules_hit_on_blocker(&mut self, weapon: u32, target: u32, part: &str, part_mult: f32, roll: f32, scale: f32, from_front: bool, is_power: bool) -> Option<(HitResultView, bool, bool)> {
        self.rules_hit_inner(0x14, weapon, None, target, part, part_mult, 1, false, false, roll, false, scale, true, from_front, is_power)
    }

    /// Whether the player's hit with `weapon` on something of `target`'s is a critical one
    /// (`roll`: 0 to 1), for the weapon in its hand, which the damage formula does not hit.
    pub fn strikes_critical(&mut self, weapon: u32, target: u32, in_vats: bool, roll: f32) -> bool {
        let flags = self.weapon_mods_on(weapon);
        let (GameLayer::Running(g, ..), Some(cd)) = (self, data()) else { return false };
        let Some(w) = cd.forms.weapons.get(&FormId(weapon)) else { return false };
        let w = w.modded(flags);
        let me = crate::hitrules::attacker(g, &cd.rules, FormId::PLAYER_REF, &w, false, in_vats);
        let (mine, its) = crate::hitrules::hit_perks(g, FormId::PLAYER_REF, FormId(weapon), FormId(target));
        roll * 100.0 < fnv_combat::damage::crit_chance(&cd.rules, &w, &me, &mine, &its)
    }

    pub fn rules_melee_on_player(&mut self, attacker_ref: u32, weapon: u32, roll: f32, blocking: bool, from_front: bool, scale: f32, is_power: bool) -> Option<(HitResultView, bool, bool)> {
        self.rules_hit_inner(attacker_ref, weapon, None, 0x14, "Torso", 1.0, 1, false, false, roll, false, scale, blocking, from_front, is_power)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rules_hit_inner(
        &mut self,
        attacker_ref: u32,
        weapon: u32,
        ammo: Option<u32>,
        target: u32,
        part: &str,
        part_mult: f32,
        projectiles: u32,
        sneak: bool,
        in_vats: bool,
        roll: f32,
        unaware: bool,
        scale: f32,
        blocking: bool,
        from_front: bool,
        is_power: bool,
    ) -> Option<(HitResultView, bool, bool)> {
        self.rules_hit_by(attacker_ref, weapon, ammo, target, part, part_mult, projectiles, sneak, in_vats, roll, unaware, scale, blocking, from_front, is_power, &mut None)
    }

    #[allow(clippy::too_many_arguments)]
    fn rules_hit_by(
        &mut self,
        attacker_ref: u32,
        weapon: u32,
        ammo: Option<u32>,
        target: u32,
        part: &str,
        part_mult: f32,
        projectiles: u32,
        sneak: bool,
        in_vats: bool,
        roll: f32,
        unaware: bool,
        scale: f32,
        blocking: bool,
        from_front: bool,
        is_power: bool,
        by: &mut Option<fnv_combat::damage::Attacker>,
    ) -> Option<(HitResultView, bool, bool)> {
        let cd = data()?;
        // The player's weapon with its mods on (more damage, a silencer's...).
        let flags = if attacker_ref == 0x14 { self.weapon_mods_on(weapon) } else { 0 };
        let GameLayer::Running(g, ..) = self else { return None };
        let hit = crate::hitrules::Hit { attacker: attacker_ref, weapon, mods: flags, ammo, target, part, part_mult, projectiles, sneak, in_vats, roll, unaware, scale, blocking, from_front, is_power };
        let d = crate::hitrules::volley_hit(cd, g, &hit, by, &mut |g| hit_magic(g, FormId(attacker_ref), Some(FormId(weapon)), FormId(target)))?;
        // An arm crippled by this hit disarms (`crate::gamedisarm`).
        if let (false, Some(code)) = (d.view.died, d.crippled_arm) {
            crate::gamedisarm::note_cripple(FormId(target), code);
        }
        if d.view.critical && !d.immune {
            crit_magic(g, cd.forms.weapons.get(&FormId(weapon))?, FormId(attacker_ref), FormId(target), d.view.died);
        }
        if d.view.died {
            self.meltdown(attacker_ref, weapon, target, energy(cd, weapon));
        }
        Some((d.view, d.blocked, d.staggered))
    }

    /// The reaction to hits that left their victims alive (`hits`: victim, attacker, where
    /// the attacker stands), as NVForever's engine runs it in its detection round
    /// (nvforever detection.rs; `fnv_game::provocation`, `crate::crime`): the victim may
    /// turn on its attacker (a grudge; on the player: an assault, a crime), is alarmed,
    /// and, as it now knows who hit it, fights them (the port measures no sight, so the
    /// round's own detection is stood in for by `start_combat`); its allies take up the
    /// fight (Assistance) and the comrades near (`near`) are alarmed. Back: who fights the
    /// player now among `near`, and whether each flees instead (a cowardly one, a child:
    /// `Game::always_flees`, `Game::never_fights`); and lines for the log.
    pub fn react_to_hits(&mut self, hits: &[(u32, u32, [f32; 3])], near: &[(u32, [f32; 3])], fleeing: &std::collections::HashMap<u32, bool>, checks: &mut FleeChecks) -> (Vec<(u32, bool)>, Vec<String>) {
        let GameLayer::Running(g, ..) = self else { return (Vec::new(), Vec::new()) };
        let mut log = Vec::new();
        g.begin_detection_round();
        g.end_detection_hostility();
        for &(v, by, _) in hits {
            let (v, by) = (FormId(v), FormId(by));
            if g.is_dead(v) {
                continue;
            }
            if g.attacked_by(v, by) {
                log.push(format!("Hit reaction: {} turns on {} (attacked)", g.data.name(v), g.data.name(by)));
            }
        }
        for &(v, by, at) in hits {
            let (v, by) = (FormId(v), FormId(by));
            if g.is_dead(v) {
                continue;
            }
            g.hurt_by(v, by, at);
            if g.would_attack(v, by) && !g.awareness.state(v).in_combat() {
                g.start_combat(v, by);
            }
        }
        let allies = g.call_allies();
        g.settle_awareness();
        let map: std::collections::BTreeMap<FormId, [f32; 3]> = near.iter().map(|(r, p)| (FormId(*r), *p)).collect();
        let alarmed = g.raise_alarms(&map);
        g.end_detection_round();
        let _ = g.awareness.take_changes();
        if allies > 0 || alarmed > 0 {
            log.push(format!("Hit reaction: {allies} allies take up the fight, {alarmed} comrades alarmed"));
        }
        let player_at = g.world.peek(FormId::PLAYER_REF).map(|s| s.pos);
        let mut out = Vec::new();
        for &(r, _) in near {
            let id = FormId(r);
            // One a script holds in place (SetRestrained) fights no more [NVForever fnv-game awareness.rs].
            if g.is_dead(id) || g.extra.get(&id).is_some_and(|e| e.restrained) {
                continue;
            }
            let fights = g.awareness.actors.get(&id).is_some_and(|w| w.state.in_combat() && w.targets.contains_key(&FormId::PLAYER_REF));
            if !fights {
                continue;
            }
            let flees = fleeing.contains_key(&r) || flees_now(data(), g, id, FormId::PLAYER_REF, checks, &mut log);
            if flees && !fleeing.contains_key(&r) {
                if let Some(at) = player_at {
                    g.start_flight(id, FormId::PLAYER_REF, at);
                }
            }
            out.push((r, flees));
        }
        (out, log)
    }

    /// The sound a shot of `weapon` (with mod flags `mods`) makes for detection: its sound
    /// level (WEAP VNAM, a Silence mod's Silent) as the game settings value it
    /// (iSoundLevelLoud 100, Normal 50, Silent 10) [NVForever detection.rs `hear_shot`].
    pub fn shot_sound(&self, weapon: u32, mods: u8) -> f64 {
        let GameLayer::Running(g, ..) = self else { return 0.0 };
        let Some(w) = data().and_then(|d| d.forms.weapons.get(&FormId(weapon))) else { return 0.0 };
        let level = if mods == 0 { w.sound_level.clone() } else { w.modded(mods).sound_level };
        level.map_or(0.0, |l| fnv_game::detection::Settings::read(g).firing_sound(&l))
    }

    /// Actor `by` attacks `on`: what it says of it, when its timer lets it.
    pub fn attack_line(&mut self, by: u32, on: u32, weapon: Option<u32>, power: bool) {
        let explosive = weapon.is_some_and(|w| self.flying_shot(w, None).is_some_and(|(_, chain)| chain.explosion.is_some()));
        if let GameLayer::Running(g, ..) = self {
            g.attack_line(FormId(by), Some(FormId(on)), power, explosive);
        }
    }

    /// What a sound level's name is worth to detection (an explosion's).
    pub fn noise_level(&self, level: &str) -> f64 {
        let GameLayer::Running(g, ..) = self else { return 0.0 };
        fnv_game::detection::Settings::read(g).firing_sound(level)
    }

    /// The noises made since the last round and those scripts made (`npcsense::hear`).
    pub fn hear_noises(&mut self, me: &PlayerSense, people: &[Seen], noises: Vec<fnv_game::awareness::DetectionEvent>, reach: f32, clear: impl FnMut([f32; 3], [f32; 3]) -> bool, log: &mut Vec<String>) {
        let GameLayer::Running(g, ..) = self else { return };
        npcsense::hear(g, me, people, noises, reach, clear, log);
    }

    /// How the people near move, for IsMoving, IsRunning, IsSneaking and detection.
    pub fn tell_motions(&mut self, people: &[(u32, bool, bool)]) {
        let GameLayer::Running(g, ..) = self else { return };
        npcsense::tell_motions(g, people);
    }

    /// How far the game's detection reaches (fSneakMaxDistance, outdoors times
    /// fSneakExteriorDistanceMult).
    pub fn detection_reach(&self, exterior: bool) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 0.0 };
        fnv_game::detection::Settings::read(g).max_distance(exterior) as f32
    }

    /// A detection round's measures (NVForever docs/design/detection.md §3, as its engine's
    /// `detection.rs` measures it, for the actors near the player), for some of them: each
    /// actor of `people` measures the player (distance, its line of sight from its eyes to
    /// the player's chest as `people` give it, its field of view, the light at the player,
    /// the player's movement, sneak and shots: `Game::detect`) and keeps the threat it sees
    /// (`observe_threat`). Each actor's band of the player (0 hidden, 1 noticed, 2
    /// detected) is added to `bands`, the changes to `log`. The port measures a round's
    /// actors a few a frame and then settles it ([`GameLayer::detection_settle`]): the whole
    /// round in one frame took 12-54 ms at 500 MHz (device log 2026-12-02). The measures
    /// are kept a second (`forget_older_than`), more than a round's frames.
    pub fn detection_measure(&mut self, me: &PlayerSense, people: &[Seen], bands: &mut Vec<(u32, u8)>, log: &mut Vec<String>) {
        let GameLayer::Running(g, ..) = self else { return };
        let mut t = crate::now_us();
        npcsense::measure_player(g, me, people, bands, log, &mut |k| t = detect_us(k, t));
    }

    pub fn sense_fighters(&mut self, me: &PlayerSense, observers: &[Seen], nearby: &[Seen], scan: &mut FightScan, clear: impl FnMut([f32; 3], [f32; 3]) -> bool, light: impl Fn([f32; 3]) -> f64) {
        let GameLayer::Running(g, ..) = self else { return };
        npcsense::sense_fighters(g, me, observers, nearby, scan, clear, light);
        g.end_detection_round();
    }

    /// A detection round's end, after its measures ([`GameLayer::detection_measure`]):
    /// measures older than a second are forgotten, awareness that went unmeasured is lost;
    /// then the hits (`attacked_by`, `hurt_by`), allies, states and alarms as
    /// `react_to_hits`. A hit settles at once, on the measures already kept. Back: who
    /// fights the player among `people`, or runs from anyone (actor, enemy, whether it flees); lines go to `log`.
    pub fn detection_settle(
        &mut self,
        people: &[Seen],
        hits: &[(u32, u32, [f32; 3])],
        checks: &mut FleeChecks,
        log: &mut Vec<String>,
    ) -> Vec<(u32, u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        settle(g, people, hits, checks, log)
    }

    /// Why `r` would attack the player now, for the log.
    pub fn why_hostile(&mut self, r: u32) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        g.hostility_text(FormId(r), FormId::PLAYER_REF).unwrap_or_else(|| "called by an ally or alarmed".into())
    }

    /// Whether actor `r` is out cold (knocked out, or SetUnconscious), and whether it is
    /// getting up (its knockout's last stage, which the port ends with
    /// [`GameLayer::finish_getting_up`]) [NVForever unconscious.md §2].
    pub fn out_cold(&self, r: u32) -> (bool, bool) {
        let GameLayer::Running(g, ..) = self else { return (false, false) };
        let id = FormId(r);
        if g.is_dead(id) {
            return (false, false);
        }
        match g.knockout(id) {
            Some(k) => (k.lying(), !k.lying()),
            None => (g.is_out_cold(id), false),
        }
    }

    /// The throw a knockdown gave the player's body, once.
    pub fn player_shove(&mut self) -> Option<glam::Vec3> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.take_shove(FormId::PLAYER_REF).map(glam::Vec3::from)
    }

    /// Lays the player down as an explosion does (the checking script's `knock`).
    #[cfg(feature = "devscript")]
    pub fn knock_player(&mut self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.knock_down(FormId::PLAYER_REF, None, [120.0, 0.0, 160.0])
    }

    /// Actor `r` has got up (its get-up shown): its knockout ends.
    pub fn finish_getting_up(&mut self, r: u32) {
        if let GameLayer::Running(g, ..) = self {
            g.finish_getting_up(FormId(r));
        }
    }

    /// The player's shot of `weapon` struck object `r` (a loose object): its OnHit and
    /// OnHitWith blocks run (`Game::hit_object`: the tutorial's sarsaparilla bottles count
    /// the player's shots in theirs, `VCG02TargetSCRIPT`). Whether a block ran.
    pub fn hit_object(&mut self, r: u32, weapon: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let info = fnv_game::combat::HitInfo { attacker: Some(FormId::PLAYER_REF), weapon: (weapon != 0).then_some(FormId(weapon)), ..Default::default() };
        g.hit_object(FormId(r), info)
    }

    /// The armour `r` has equipped (NVForever's inventory).
    pub fn equipped_armour(&self, r: u32) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.world.peek(FormId(r)).and_then(|s| s.inventory.as_ref()).map(|inv| inv.equipped().into_iter().filter(|w| g.data.sig(*w).as_ref() == Some(b"ARMO")).map(|w| w.0).collect()).unwrap_or_default()
    }

    /// The gun `r` holds, when the port cooked it (`guns`: by weapon).
    pub fn equipped_gun<V>(&self, r: u32, guns: &std::collections::HashMap<u32, V>) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).and_then(|s| s.inventory.as_ref()).and_then(|inv| inv.equipped().into_iter().find(|w| guns.contains_key(&w.0))).map(|w| w.0)
    }

    /// The equipped weapon and, if it can be used in place of a close-range weapon,
    /// an explosive the actor actually carries.
    pub fn npc_gear(&self, r: u32, allow_throw: bool) -> (Option<u32>, Option<u32>) {
        let (GameLayer::Running(g, ..), Some(cd)) = (self, data()) else { return (None, None) };
        gear_of(g, cd, FormId(r), allow_throw)
    }

    /// The weapons built into creature `r` that it fights with: each one's limb still
    /// whole, and how `fnv_combat::body_weapon` ranks it [NVForever body_weapons.rs
    /// `attach`, `switch`: not "Player Only" nor "Not Used In Normal Combat", no blast for a
    /// combat style that ignores damaging itself]; and whether its style is Ranged Only.
    pub fn body_weapons(&mut self, r: u32, limb: impl Fn(u32) -> Option<u16>) -> (Vec<(u32, fnv_combat::body_weapon::Arm)>, bool) {
        let (GameLayer::Running(g, ..), Some(cd)) = (self, data()) else { return Default::default() };
        let r = FormId(r);
        let mut arms = Vec::new();
        let carried: Vec<FormId> = g.world.get(r).ok().and_then(|s| s.inventory.as_ref()).map(|inv| inv.iter().filter(|x| x.1 > 0).map(|x| x.0).collect()).unwrap_or_default();
        for id in carried {
            let Some(w) = cd.forms.weapons.get(&id).filter(|w| w.embedded && !w.has_flag("Player Only") && !w.has_flag("Not Used In Normal Combat")) else { continue };
            let gun = fnv_combat::damage::AttackKind::of(w) == fnv_combat::damage::AttackKind::Gun && cd.forms.chain(id, None).is_some_and(|c| c.projectile.is_some());
            let blast = if gun { crate::hitrules::weapon_reach(cd, id.0).blast } else { 0.0 };
            arms.push((id.0, fnv_combat::body_weapon::Arm {
                melee: !gun,
                min_range: w.min_range,
                max_range: w.max_range,
                blast,
                dps: fnv_combat::body_weapon::damage_per_second(w.base_damage, w.projectile_count, w.attack_shots_per_sec, w.fire_rate),
                usable: limb(id.0).is_none_or(|c| !g.is_crippled(r, c)),
            }));
        }
        if arms.is_empty() {
            return (arms, false);
        }
        let style = g.combat_style(r);
        if style.as_ref().is_some_and(|s| s.ignore_damaging_self) {
            arms.iter_mut().for_each(|a| a.1.blast = 0.0);
        }
        (arms, style.is_some_and(|s| s.weapon_restrictions == 2))
    }

    pub fn spend_npc_throw(&mut self, actor: u32, weapon: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let actor = FormId(actor);
        !g.is_dead(actor) && matches!(g.world.remove_item(actor, FormId(weapon), 1), Ok(1))
    }

    /// `forward`: its skeleton's forward length and its target's (the player's), at scale 1.
    pub fn natural_attack(&self, r: u32, folder: Option<&str>, scale: f32, forward: Option<(f32, f32)>) -> Option<nvv_game::creature_attacks::NaturalAttack> {
        let GameLayer::Running(g, ..) = self else { return None };
        crate::hitrules::natural_attack(g, r, folder, scale, forward)
    }

    /// The hit's unarmed effect is tied to the creature's attack group (CREA EAMT),
    /// applying active block mitigation when `blocking && from_front`.
    /// Returns `(damage_dealt, blocked, staggered)`.
    pub fn creature_blow_with_block(&mut self, attacker: u32, raw: f32, group: Option<&str>, blocking: bool, from_front: bool, scale: f32) -> (f32, bool, bool) {
        let is_power = group.is_some_and(|g| g.to_ascii_lowercase().contains("power"));
        let apply_effect = !(blocking && from_front && !is_power);
        if apply_effect {
            if let GameLayer::Running(g, ..) = self {
                let caster = FormId(attacker);
                let effect = g.unarmed_effect(caster).filter(|(_, needs)| match needs.filter(|n| !n.eq_ignore_ascii_case("Any")) {
                    None => true,
                    Some(n) if n.to_ascii_lowercase().ends_with("power") => group.is_some_and(|a| a.eq_ignore_ascii_case(n)),
                    Some(_) => group.is_none(),
                }).map(|(item, _)| item);
                if let Some(item) = effect {
                    if !g.apply_hit_effect(FormId::PLAYER_REF, item, Some(caster)).is_empty() {
                        crate::info!("Creature attack {attacker:08X} applies effect {:08X}", item.0);
                    }
                }
            }
        }
        self.rules_blow_with_block(attacker, raw, blocking, from_front, is_power, scale).unwrap_or((0.0, false, false))
    }

    /// A fleeing actor that stopped: the cower the idle tree gives it (asked of the game,
    /// played by `crate::gameidles`) [NVForever idles.md §13].
    /// Whether a hit on `target` at `part` (that `crippled_now` its limb or not) makes it
    /// play its hit reaction: the hit that cripples the limb, and a hit on a torso crippled
    /// already by the chance iCombatCrippledTorsoHitStaggerChance (`roll`: 0 to 1); none for
    /// one that ignores crippled limbs (Actor::HitMe @fnv 0x0089a760, fallout/ai/actor.cpp).
    /// Which one: 0 torso, 1 head, 2 and 3 the left and right arm, 4 and 5 the left and
    /// right leg.
    pub fn staggers(&mut self, target: u32, part: &str, crippled_now: bool, roll: f32) -> Option<usize> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let t = FormId(target);
        let code = part_info(cd, g, t, part).condition;
        let chance = g.world.forms.setting_f32("iCombatCrippledTorsoHitStaggerChance").unwrap_or(50.0);
        let torso = code == Some(26) && g.actor_value_now(t, 26) <= 0.0 && (roll * 100.0).floor() <= chance;
        if !(crippled_now || torso) || g.actor_value_now(t, nvv_render::actors::IGNORE_CRIPPLED_LIMBS) > 0.0 {
            return None;
        }
        Some(match code {
            Some(25 | 31) => 1,
            Some(27) => 2,
            Some(28) => 3,
            Some(29) => 4,
            Some(30) => 5,
            _ => 0,
        })
    }

    /// The name of the part of the player a shot struck at `point` (`player_hit_condition`
    /// in the human body part data), "Torso" when not known.
    pub fn player_part_at(&self, point: Option<glam::Vec3>, feet: glam::Vec3, yaw: f32) -> String {
        let (Some(p), Some(cd)) = (point, data()) else { return "Torso".into() };
        let c = nvv_game::combat::player_hit_condition(p, feet, yaw);
        human_parts(cd)
            .and_then(|d| d.parts.iter().find(|bp| bp.actor_value.as_deref().and_then(fnv_game::combat::limb_condition) == Some(c)))
            .and_then(|bp| bp.name.clone())
            .unwrap_or_else(|| "Torso".into())
    }

    /// What a hit on the player's part `part` is multiplied by (its body part data).
    pub fn player_part_mult(&self, part: &str) -> f32 {
        data()
            .and_then(human_parts)
            .and_then(|d| Some(&d.parts[nvv_game::gore::part_named(d, part)?]))
            .map_or(1.0, |p| p.damage_mult)
            .max(0.0)
    }

    /// The bone V.A.T.S. aims at for `target`'s part `part` (its body part data's `BPNT`).
    pub fn part_target(&self, target: u32, part: &str) -> Option<&'static str> {
        let GameLayer::Running(g, ..) = self else { return None };
        crate::hitrules::part_target(data()?, g, FormId(target), part)
    }

    /// The limb condition a hit on `target`'s part `part` lowers (`part_info`).
    pub fn part_condition(&self, target: u32, part: &str) -> Option<u16> {
        let GameLayer::Running(g, ..) = self else { return limb_condition(part) };
        match data() {
            Some(cd) => part_info(cd, g, FormId(target), part).condition,
            None => limb_condition(part),
        }
    }

    pub fn cower(&mut self, r: u32, folder: &str) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        let idle = g.flee_idle(id, folder, &|_| false)?;
        g.ask_idle(id, idle, fnv_game::idles::IdleSource::Cower);
        Some(format!("{} cowers", g.data.name(id)))
    }

    /// A creature's bite (or an unarmed blow) of `raw` damage by `attacker_ref` on another
    /// actor `target`, through its armour (DT, DR, the floor), dealt through NVForever at
    /// body part `location` (0 the whole body) so its death and lost limb are the game's
    /// [NVForever combat-rules.md; dismemberment.md §2]. The attacker's unarmed effect
    /// rides with it as on the player.
    pub fn rules_blow_on(&mut self, attacker_ref: u32, target: u32, raw: f32, part: &str, frontal_block: bool, power: bool) -> Option<HitResultView> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let d = crate::hitrules::blow_on(cd, g, attacker_ref, target, raw, part, frontal_block, power)?;
        if let (false, Some(code)) = (d.view.died, d.crippled_arm) {
            crate::gamedisarm::note_cripple(FormId(target), code);
        }
        Some(d.view)
    }

    /// A creature's or unarmed attacker's blow of `raw` damage on the player through armour,
    /// applying active block mitigation when `blocking && from_front`.
    pub fn rules_blow_with_block(&mut self, attacker_ref: u32, raw: f32, blocking: bool, from_front: bool, is_power: bool, scale: f32) -> Option<(f32, bool, bool)> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let (dt, dr) = target_armor(g, &cd.forms, FormId::PLAYER_REF);
        let through = (raw - dt) * (1.0 - dr.clamp(0.0, cd.rules.max_armor_rating) / 100.0);
        let through = through.max(raw * cd.tuning.dt_floor).max(0.0);
        crate::hitrules::wear_player_armor(&cd.forms, g, crate::hitrules::armor_points(&cd.rules, &cd.tuning, raw, through, dt, dr, false), false);
        let dealt = through * scale;
        let (dealt, blocked, staggered) = incoming_block_outcome(&cd.tuning, dealt, blocking, from_front, is_power);
        let info = fnv_game::combat::HitInfo { attacker: Some(FormId(attacker_ref)), location: 0, blocking: blocked, base_weapon_damage: raw as f64, ..Default::default() };
        let r = g.hit(FormId::PLAYER_REF, dealt as f64, info);
        Some((r.dealt as f32, blocked, staggered))
    }

    /// What a shot of `weapon` (modded, with optional `loaded` ammo override) sends flying,
    /// when that projectile is not hitscan (a grenade, a missile, a plasma bolt, a spear)
    /// and the rules are in.
    pub fn flying_shot(&self, weapon: u32, loaded: Option<u32>) -> Option<(&'static fnv_combat::data::ProjectileStats, fnv_combat::data::ShotChain)> {
        let cd = data()?;
        let w = self.modded_weapon_stats(weapon)?;
        let chain = cd.forms.chain_with(FormId(weapon), &w, loaded.map(FormId));
        let p = cd.forms.projectiles.get(&chain.projectile?)?;
        let flies = !p.has("Hitscan") && !matches!(p.kind.as_deref(), Some("Beam") | Some("Continuous Beam"));
        flies.then_some((p, chain))
    }

    /// One actor (or the player) caught by `attacker`'s explosion (set off by `weapon`'s
    /// shot) with `damage` after its falloff: the blast's damage through the target's DT
    /// and DR with the perks' entries (`damage::blast_hit`), dealt through NVForever as an
    /// explosion's hit. None without the rules.
    pub fn rules_blast(&mut self, attacker_ref: u32, weapon: u32, target: u32, damage: f32, scale: f32, roll: f32) -> Option<HitResultView> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let (a_id, t_id, w_id) = (FormId(attacker_ref), FormId(target), FormId(weapon));
        // The owner's skill with the weapon that set it off, as a shot's (Explosion::GetDamage
        // @fnv 0x009b0f80, fallout/ai/combat/explosion.cpp); none without an owner or a weapon.
        let stats = cd.forms.weapons.get(&w_id);
        let skill = stats.filter(|_| attacker_ref != 0).and_then(|w| w.skill.as_deref()).and_then(fnv_game::functions::av_by_name);
        let damage = damage * skill.map_or(1.0, |c| damage::skill_bonus(&cd.rules, g.actor_value_now(a_id, c) as f32));
        let (ap, tp) = hit_perks(g, a_id, w_id, t_id);
        let (dt, dr) = target_armor(g, &cd.forms, t_id);
        let b = damage::blast_hit(&cd.rules, &cd.tuning, damage, dt, dr, &ap, &tp);
        let info = fnv_game::combat::HitInfo { attacker: Some(a_id), weapon: Some(w_id), location: 0, explosion: true, base_weapon_damage: damage as f64, ..Default::default() };
        // The blast's object effect (EXPL EITM: the incinerator's and the incendiary
        // grenade's Burning) on what it catches, before its damage [NVForever
        // hit-effects.md §1]; it does not spread further (the blast's radius chose).
        let blast = cd.forms.weapons.get(&w_id).and_then(|ws| cd.forms.chain_with(w_id, ws, None).explosion).and_then(|e| cd.forms.explosions.get(&e));
        let blast_effect = blast.and_then(|e| e.enchantment);
        if let Some(e) = blast_effect.filter(|_| !g.is_dead(t_id)) {
            if g.apply_hit_effect(t_id, e, Some(a_id)).iter().any(|a| !a.extended) {
                crate::info!("Hit effect: the blast's {} on {}", g.data.name(e), g.data.name(t_id));
            }
        }
        if t_id == FormId::PLAYER_REF {
            crate::hitrules::wear_player_armor(&cd.forms, g, crate::hitrules::armor_points(&cd.rules, &cd.tuning, b.modified, b.dealt, b.dt, b.dr, false), false);
        }
        let r = g.hit(t_id, (b.dealt * scale) as f64, info);
        if let (true, false, Some((code, _))) = (r.crippled, r.died, r.limb) {
            crate::gamedisarm::note_cripple(t_id, code);
        }
        // The blast's share on each limb its body has (the torso and legs) [NVForever
        // nvf-play combat.rs `blast_limb_hits`, `blast_limbs`; crippled-limbs.md §5]; none
        // when it killed, knocked out or did not touch the actor.
        if !r.immune && !r.died && !r.knocked_out && r.dealt > 0.0 {
            let limbs = crate::hitrules::blast_limbs_of(cd, g, t_id, r.dealt * f64::from(stats.map_or(1.0, |w| w.limb_dmg_mult.max(0.0))));
            for (code, _, crippled) in g.blast_limbs(t_id, Some(a_id), &limbs) {
                if crippled {
                    crate::info!("The blast cripples limb {code} of {}", g.data.name(t_id));
                    crate::gamedisarm::note_cripple(t_id, code);
                }
            }
        }
        // Knocked down [documented: the EXPL flags "Knock Down - Always" / "By Formula",
        // the Explosion Knockdown Formula, by Agility]: the game lays the actor down
        // (unconscious.md §5), shown as a knockout (`World::knockouts_frame`; the player's:
        // `World::player_down_frame`).
        if let Some(x) = blast.filter(|_| !r.died && !r.immune) {
            let always = x.flags.iter().any(|f| f == "Knock Down - Always");
            let by_formula = x.flags.iter().any(|f| f == "Knock Down - By Formula");
            let avoid_by = if g.tweaks.knockdown_by_strength { fnv_game::actor_values::STRENGTH } else { fnv_game::actor_values::AGILITY };
            let agility = fnv_game::functions::actor_value_capped(g, t_id, avoid_by) as f32;
            let chance = if always {
                1.0
            } else if by_formula {
                damage::knockdown_chance(&cd.rules, r.dealt as f32, agility, (r.health + r.dealt) as f32, r.max_health as f32)
            } else {
                0.0
            };
            if chance > 0.0 && roll < chance && g.knock_down(t_id, Some(a_id), [0.0, 0.0, 0.0]) {
                crate::info!("Knockdown: the blast knocks {} down ({:.0}% chance)", g.data.name(t_id), chance * 100.0);
            }
        }
        let grazed = b.dt > 0.5 && b.modified > 0.0 && b.dealt <= b.modified * (cd.tuning.dt_floor + 0.02);
        if r.died {
            self.meltdown(attacker_ref, weapon, target, energy(cd, weapon));
        }
        Some(HitResultView { dealt: r.dealt as f32, critical: false, sneak: false, health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32, dt: b.dt, dr: b.dr, crippled: r.crippled, grazed })
    }

    /// The cone (half-angle, degrees) the player's next shot with `weapon` leaves in: the
    /// game's gun spread formula (modded weapon, loaded ammo's Spread Mod, bloom, aiming,
    /// moving, running, crouched, crippled arms, Strength/skill perks) with `Calculate Gun Spread`.
    #[allow(clippy::too_many_arguments)]
    pub fn player_spread(&mut self, weapon: u32, aiming: bool, moving: bool, running: bool, sneaking: bool, airborne: bool, bloom: f32, loaded: Option<u32>) -> Option<f32> {
        self.player_spreads(weapon, aiming, moving, running, sneaking, airborne, bloom, loaded).map(|s| s.1)
    }

    /// The player's own spread (PSp: the gun spread formula before the weapon's own spread
    /// and the bloom, `Calculate Gun Spread` applied) aiming `weapon` as now: what sets the
    /// scope's sway [documented: GECK wiki "Gun Spread Formula (New Vegas)"; NVForever
    /// weapon-scopes.md §5].
    pub fn player_psp(&mut self, weapon: u32, moving: bool, running: bool, sneaking: bool, airborne: bool) -> Option<f32> {
        self.player_spreads(weapon, true, moving, running, sneaking, airborne, 0.0, None).map(|s| s.0)
    }

    /// What the player's perks make of a throw's speed (Heave Ho!; entry point 59).
    pub fn throw_perks(&mut self, weapon: u32) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 1.0 };
        let (m, _) = g.entry_point_with(FormId::PLAYER_REF, fnv_game::perks::MODIFY_THROWING_VELOCITY, &[Some(FormId(weapon))], 1.0);
        if m.is_finite() && m > 0.0 { m as f32 } else { 1.0 }
    }

    /// (PSp, the cone) of [`Self::player_spread`].
    #[allow(clippy::too_many_arguments)]
    fn player_spreads(&mut self, weapon: u32, aiming: bool, moving: bool, running: bool, sneaking: bool, airborne: bool, bloom: f32, loaded: Option<u32>) -> Option<(f32, f32)> {
        let cd = data()?;
        let w = self.modded_weapon_stats(weapon)?;
        let chain = cd.forms.chain_with(FormId(weapon), &w, loaded.map(FormId));
        let effects: Vec<&AmmoEffect> = chain.ammo_effects.iter().filter_map(|e| cd.forms.ammo_effects.get(e)).collect();
        let GameLayer::Running(g, ..) = self else { return None };
        use fnv_game::actor_values as avs;
        let p = FormId::PLAYER_REF;
        let skill = w.skill.as_deref().and_then(fnv_game::functions::av_by_name).map_or(0.0, |c| g.actor_value_now(p, c) as f32);
        let (str_cut, _) = g.entry_point_with(p, fnv_game::perks::MODIFY_WEAPON_STRENGTH_REQ, &[Some(FormId(weapon))], 0.0);
        let (aim_div, _) = g.entry_point_with(p, fnv_game::perks::MODIFY_AIMING_MOVE_SPEED, &[Some(FormId(weapon))], 1.0);
        let s = fnv_combat::spread::Stance {
            aiming,
            moving,
            running,
            sneaking,
            airborne,
            right_arm_crippled: g.actor_value_now(p, fnv_game::combat::RIGHT_ARM) <= 0.0,
            left_arm_crippled: g.actor_value_now(p, fnv_game::combat::LEFT_ARM) <= 0.0,
            head_crippled: g.actor_value_now(p, 25) <= 0.0,
            skill,
            strength: g.actor_value_now(p, avs::STRENGTH) as f32,
            aiming_move_divisor: (aim_div as f32).max(1.0),
            strength_req_cut: str_cut as f32,
        };
        let actor = fnv_combat::spread::actor_spread(&cd.rules, &cd.tuning, &w, &s);
        let ops = entry_ops(g, p, &[fnv_game::perks::CALCULATE_GUN_SPREAD], &[Some(FormId(weapon))], None);
        let actor = damage::PerkHooks::gun_spread(&ops, actor);
        Some((actor, fnv_combat::spread::cone_deg(actor, bloom.max(0.0), &w, &effects)))
    }

    /// The cone (half-angle, degrees) VATS works its chances from for `weapon`: modded weapon,
    /// loaded ammo's Spread Mod, Strength requirement cut, crippled limbs, and skill share.
    pub fn vats_cone(&mut self, weapon: u32, loaded: Option<u32>) -> Option<f32> {
        let cd = data()?;
        let w = self.modded_weapon_stats(weapon)?;
        let chain = cd.forms.chain_with(FormId(weapon), &w, loaded.map(FormId));
        let effects: Vec<&AmmoEffect> = chain.ammo_effects.iter().filter_map(|e| cd.forms.ammo_effects.get(e)).collect();
        let GameLayer::Running(g, ..) = self else { return None };
        use fnv_game::actor_values as avs;
        let p = FormId::PLAYER_REF;
        let skill = w.skill.as_deref().and_then(fnv_game::functions::av_by_name).map_or(0.0, |c| g.actor_value_now(p, c) as f32);
        let (str_cut, _) = g.entry_point_with(p, fnv_game::perks::MODIFY_WEAPON_STRENGTH_REQ, &[Some(FormId(weapon))], 0.0);
        let s = fnv_combat::spread::Stance {
            skill,
            strength: g.actor_value_now(p, avs::STRENGTH) as f32,
            right_arm_crippled: g.actor_value_now(p, fnv_game::combat::RIGHT_ARM) <= 0.0,
            left_arm_crippled: g.actor_value_now(p, fnv_game::combat::LEFT_ARM) <= 0.0,
            head_crippled: g.actor_value_now(p, 25) <= 0.0,
            aiming_move_divisor: 1.0,
            strength_req_cut: str_cut as f32,
            ..Default::default()
        };
        let actor = fnv_combat::spread::vats_actor_spread(&cd.rules, &cd.tuning, &w, &s);
        Some(fnv_combat::spread::cone_deg(actor, 0.0, &w, &effects))
    }

    /// The spread cone (half-angle, degrees) of `actor` firing `weapon` standing, not
    /// aiming down its sights: the gun spread formula with its skill, Strength and limbs,
    /// as the player's ([`Self::player_spread`]; NVForever fnv_combat::spread).
    pub fn npc_cone(&mut self, actor: u32, weapon: u32, aiming: bool) -> Option<f32> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        crate::hitrules::npc_cone(cd, g, actor, weapon, aiming)
    }

    /// An actor value of `actor` now (a limb's condition, 25 to 31), when the game runs.
    pub fn actor_value(&mut self, actor: u32, code: u16) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(g.actor_value_now(FormId(actor), code) as f32)
    }

    /// The game's VATS hit settings, when the rules are in.
    pub fn vats_hit_tuning(&self) -> Option<fnv_combat::vats::HitTuning> {
        Some(data()?.rules.vats_hit)
    }

    /// The player landed on land after falling `height` units (the feet's highest point to
    /// where they landed): Actor::Move @fnv 0x008a62b0. Above `fJumpFallHeightMin` it costs
    /// `fJumpFallHeightMult` × (height − min)^`fJumpFallHeightExponent` health; each leg, at
    /// `iFallLegDamageChance` percent (50, the exe's default), loses `fFallLegDamageMult` of
    /// it in condition points; the landing sound is the heavy one above
    /// `fHardLandingDamageThreshold`. The exe defaults no plugin sets: the factor 0.0252 and
    /// the leg share 0.5 [NVForever falls.rs, fitted to captures of the original]; with no
    /// threshold, the heavy sound in heavy armour [NVForever falls.rs]. God mode spares the
    /// health (`Game::hit`) and the legs. `leg_rolls` are uniform in [0, 1).
    pub fn player_fell(&mut self, height: f32, leg_rolls: [f32; 2]) -> Option<FallHit> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = FormId::PLAYER_REF;
        let w = &g.world;
        let min = w.setting_f32("fJumpFallHeightMin").unwrap_or(600.0);
        let exponent = w.setting_f32("fJumpFallHeightExponent").unwrap_or(1.65);
        let mult = w.setting_f32("fJumpFallHeightMult").unwrap_or(0.0252);
        if height <= min {
            return None;
        }
        let damage = mult * (height - min).powf(exponent);
        if !(damage > 0.0) {
            return None;
        }
        let heavy = match w.setting_f32("fHardLandingDamageThreshold") {
            Some(t) => damage > t,
            None => fnv_game::combat::worn_armor_class(w, p) == fnv_sim::forms::ArmorClass::Heavy,
        };
        let leg_share = w.setting_f32("fFallLegDamageMult").unwrap_or(0.5);
        let chance = w.setting_f32("iFallLegDamageChance").unwrap_or(50.0);
        let spared = g.toggles.god_mode || g.immortal_mode() > 0;
        g.hit(p, damage as f64, fnv_game::combat::HitInfo::default());
        let max = g.health_of(p).1;
        let mut legs = [false; 2];
        for (k, code) in [fnv_game::combat::LEFT_MOBILITY, fnv_game::combat::RIGHT_MOBILITY].into_iter().enumerate() {
            if !spared && leg_rolls[k] * 100.0 < chance {
                let hit = fnv_game::combat::LimbHit { condition: code, health_percent: 0.0, damage: (damage * leg_share) as f64, points: true };
                g.damage_limb(p, hit, max);
                legs[k] = true;
            }
        }
        Some(FallHit { damage, legs, heavy })
    }

    /// The health shares of the heartbeat at low health: `fPlayerHealthHeartbeatSlow` and
    /// `fPlayerHealthHeartbeatFast` (`nvv_game::heartbeat`).
    pub fn heartbeat_shares(&mut self) -> (f32, f32) {
        let GameLayer::Running(g, ..) = self else { return (nvv_game::heartbeat::SLOW, nvv_game::heartbeat::FAST) };
        let w = &g.world;
        (w.setting_f32("fPlayerHealthHeartbeatSlow").unwrap_or(nvv_game::heartbeat::SLOW), w.setting_f32("fPlayerHealthHeartbeatFast").unwrap_or(nvv_game::heartbeat::FAST))
    }

    /// Reads the player's current speed multiplier (SpeedMult, worn armor class, crippled legs),
    /// encumbrance flag, and crippled arm/head status.
    pub fn player_mobility(&mut self) -> PlayerMobility {
        let GameLayer::Running(g, ..) = self else { return PlayerMobility::default() };
        let p = FormId::PLAYER_REF;
        let overencumbered = g.world.encumbrance(p).is_ok_and(|e| e.over);
        // The Modify Run Speed perks (Travel Light) [NVForever nvf-play combat.rs].
        let run = g.entry_point(p, fnv_game::perks::MODIFY_RUN_SPEED, 1.0).0.clamp(0.1, 5.0);
        let move_mult = (g.move_speed_mult(p) * g.leg_speed_mult(p) * run).clamp(0.25, 3.0) as f32;
        let left_arm_crippled = g.is_crippled(p, fnv_game::combat::LEFT_ARM);
        let right_arm_crippled = g.is_crippled(p, fnv_game::combat::RIGHT_ARM);
        let head_crippled = g.is_crippled(p, fnv_game::combat::HEAD);
        // One crippled leg is enough for the limp (NVForever actors.md §8.11), unless the
        // legs do not count (IgnoreCrippledLimbs, as GetActorWalkSpeed @fnv 0x00647d10).
        let leg_crippled = (g.is_crippled(p, fnv_game::combat::LEFT_MOBILITY) || g.is_crippled(p, fnv_game::combat::RIGHT_MOBILITY))
            && g.actor_value_now(p, nvv_render::actors::IGNORE_CRIPPLED_LIMBS) <= 0.0;
        use fnv_game::combat::{HEAD, LEFT_ARM, LEFT_MOBILITY, RIGHT_ARM, RIGHT_MOBILITY, TORSO};
        let limbs = [HEAD, TORSO, LEFT_ARM, RIGHT_ARM, LEFT_MOBILITY, RIGHT_MOBILITY].map(|c| g.is_crippled(p, c));
        PlayerMobility { move_mult, overencumbered, left_arm_crippled, right_arm_crippled, head_crippled, leg_crippled, limbs }
    }

    /// Whether things of `base` are what Rex's Search and Mark marks: chems and Stimpaks,
    /// guns and energy weapons, ammunition [NVForever nvf-play perk_marks.rs `searched`].
    pub fn searched_item(&self, base: u32) -> bool {
        use fnv_game::actor_values::{ENERGY_WEAPONS, GUNS};
        use fnv_game::data::IngestibleDef;
        let GameLayer::Running(g, ..) = self else { return false };
        let base = FormId(base);
        match g.data.sig(base).as_ref() {
            Some(b"ALCH") => g.data.ingestibles.get(&base).is_some_and(|i| i.equip_type == IngestibleDef::CHEMS || i.equip_type == IngestibleDef::STIMPAK),
            Some(b"WEAP") => g.data.weapon_skills.get(&base).is_some_and(|s| *s == GUNS as i64 || *s == ENERGY_WEAPONS as i64),
            Some(b"AMMO") => true,
            _ => false,
        }
    }

    /// Returns a 1:1 FNV refusal message when fast travel is blocked by script override,
    /// location flags/interior, or over-encumbrance (unless the player has Long Haul).
    pub fn fast_travel_refusal(&mut self, inside: bool, world: u32) -> Option<String> {
        use crate::gamewords::said;
        let GameLayer::Running(g, ..) = self else { return None };
        let p = FormId::PLAYER_REF;
        if g.player.fast_travel.travel_disabled {
            return Some(said(g, "sNoFastTravelScriptBlock", "Fast travel is currently unavailable from this location."));
        }
        // Losing health: an effect at work that takes it (PlayerCharacter::CanFastTravel
        // @fnv 0x0093d660).
        let hurting = g.effects.iter().any(|e| {
            e.target == p && !e.inactive && e.change.is_some_and(|c| c.code == fnv_game::combat::HEALTH && c.kind == fnv_game::aid::ChangeKind::PerSecond && c.amount < 0.0 && !c.suspended)
        });
        if hurting {
            return Some(said(g, "sFastTravelNoTravelHealthDamage", "You can't fast travel while taking health damage"));
        }
        let cell = g.world.peek(p).and_then(|s| s.cell);
        if !g.tweaks.unsafe_fast_travel {
            let world_id = cell.and_then(|c| g.world.placed.world_of(c)).or((!inside).then_some(FormId(world)));
            let forbids = match cell {
                Some(c) => g.place_forbids_travel(Some(c), world_id),
                None => inside,
            };
            if forbids {
                return Some(said(g, "sNoFastTravelCell", if inside { "You cannot fast travel from indoors." } else { "Fast travel is currently unavailable from this location." }));
            }
        }
        let over = g.world.encumbrance(p).is_ok_and(|e| e.over);
        if over && !g.player_has_entry(fnv_game::perks::HAS_FAST_TRAVEL_ALWAYS) {
            return Some(said(g, "sNoFastTravelOverencumbered", "You cannot fast travel while overencumbered."));
        }
        None
    }
}

/// An ammunition's short name as the HUD writes it beside the counter (its `QNAM`: "HP",
/// "JHP", "Slg"; none for standard rounds) [NVForever hud.md §4].
/// An ammunition's name as the game shows it (FULL), else its short name.
pub fn ammo_name(ammo: u32) -> Option<String> {
    let a = data()?.forms.ammo.get(&FormId(ammo))?;
    a.name.clone().or_else(|| a.short_name.clone()).filter(|n| !n.trim().is_empty())
}

pub fn ammo_label(ammo: u32) -> Option<String> {
    data()?.forms.ammo.get(&FormId(ammo))?.abbrev.clone().filter(|a| !a.trim().is_empty())
}

/// What person `r` would fight with: the weapon it holds and, holding none that shoots
/// (`allow_throw`), something to throw ([`GameLayer::npc_gear`]).
pub fn gear_of(g: &fnv_game::Game<'static>, cd: &CombatData, r: FormId, allow_throw: bool) -> (Option<u32>, Option<u32>) {
    let valid = |id: FormId| g.world.forms.item(id).is_some_and(|item| !item.not_for_npcs);
    let held = g.held_weapon(r).filter(|&(w, condition)| condition > 0.0 && valid(w)).map(|(w, _)| w);
    let close_weapon = held.is_none_or(|w| cd.forms.weapons.get(&w).is_some_and(|stats| {
        matches!(stats.anim_type.as_deref(), Some("Hand to Hand" | "Melee (1 Hand)" | "Melee (2 Hand)"))
    }));
    let explosive = if allow_throw && close_weapon {
        g.world.peek(r).and_then(|s| s.inventory.as_ref()).and_then(|inv| {
            inv.groups()
                .filter(|&(id, extra, n)| n > 0 && !extra.live && !extra.broken() && valid(id))
                .find_map(|(id, _, _)| {
                    let weapon = cd.forms.weapons.get(&id)?;
                    let projectile = cd.forms.projectiles.get(&cd.forms.chain(id, None)?.projectile?)?;
                    (weapon.anim_type.as_deref() == Some("Grenade Throw (1 Hand)") && projectile.explodes().is_some()).then_some(id.0)
                })
        })
    } else {
        None
    };
    (held.map(|w| w.0), explosive)
}

/// The NPCs' weapon files (`weapon/<id>.txt`, a loose file) read ahead on a worker while
/// they are near, so taking up a fight finds its weapon in memory: Sunny Smiles drawing
/// her rifle read it on the main thread and held the frame 224 ms (`npc.status`, device
/// 2026-12-21, reports/local/cx-room-1221/room-end.log 72.413 s). What is read is what
/// the main thread would read (`WeaponDef::load_id`), kept the same way (`World::npc_weapons`).
pub struct WeaponAhead {
    tx: std::sync::mpsc::Sender<(u32, Option<nvv_game::weapon::WeaponDef>)>,
    rx: std::sync::mpsc::Receiver<(u32, Option<nvv_game::weapon::WeaponDef>)>,
    asked: std::collections::HashSet<u32>,
    in_flight: usize,
}

impl Default for WeaponAhead {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        WeaponAhead { tx, rx, asked: Default::default(), in_flight: 0 }
    }
}

impl WeaponAhead {
    /// Reads under way at once [design].
    pub const MAX_IN_FLIGHT: usize = 2;
    /// Weapons asked for at most (each kept once read; more are read in place) [design].
    pub const MAX_ASKED: usize = 512;

    /// Asks for weapon `id`'s file unless it is kept already (`have`) or asked before.
    /// True when a read started.
    pub fn ask(&mut self, id: u32, have: bool, spawn: impl FnOnce(Box<dyn FnOnce() + Send>), load: impl FnOnce(u32) -> Option<nvv_game::weapon::WeaponDef> + Send + 'static) -> bool {
        if have || self.in_flight >= Self::MAX_IN_FLIGHT || self.asked.len() >= Self::MAX_ASKED || !self.asked.insert(id) {
            return false;
        }
        self.in_flight += 1;
        let tx = self.tx.clone();
        spawn(Box::new(move || {
            let _ = tx.send((id, load(id)));
        }));
        true
    }

    pub fn asked(&self, id: u32) -> bool {
        self.asked.contains(&id)
    }

    /// No more is asked for: what is missing is read in place.
    pub fn full(&self) -> bool {
        self.asked.len() >= Self::MAX_ASKED
    }

    /// The files read since: kept in `into` unless read there meanwhile (that one stays).
    pub fn collect(&mut self, into: &mut std::collections::HashMap<u32, Option<nvv_game::weapon::WeaponDef>>) -> usize {
        let mut n = 0;
        while let Ok((id, def)) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            into.entry(id).or_insert(def);
            n += 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn weapons_are_read_ahead_once_and_never_replace_one_kept() {
        use nvv_game::weapon::WeaponDef;
        let mut w = super::WeaponAhead::default();
        let mut jobs: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
        let def = |id: u32| { let mut d = WeaponDef::parse(""); d.id = id; d.name = format!("w{id}"); Some(d) };
        assert!(w.ask(1, false, |j| jobs.push(j), def));
        assert!(!w.ask(1, false, |j| jobs.push(j), def), "asked once");
        assert!(!w.ask(2, true, |j| jobs.push(j), def), "kept already");
        assert!(w.ask(3, false, |j| jobs.push(j), def));
        assert!(!w.ask(4, false, |j| jobs.push(j), def), "two at once");
        for j in jobs.drain(..) {
            j();
        }
        let mut kept = std::collections::HashMap::new();
        // Weapon 3 was read in place meanwhile: that one stays.
        kept.insert(3, None);
        assert_eq!(w.collect(&mut kept), 2);
        assert_eq!(kept.get(&1).and_then(|d| d.as_ref()).map(|d| d.name.as_str()), Some("w1"));
        assert!(kept.get(&3).is_some_and(|d| d.is_none()));
        assert!(w.ask(4, false, |j| jobs.push(j), def), "room again");
    }

    use super::*;
    use fnv_combat::tuning::CombatTuning;

    #[test]
    fn frontal_block_reduces_regular_blows_but_not_power_or_rear() {
        let tuning = CombatTuning::default();
        let (dealt_block, blocked, staggered) = incoming_block_outcome(&tuning, 40.0, true, true, false);
        assert!(blocked && !staggered);
        assert!(dealt_block < 40.0);

        let (dealt_rear, blocked_rear, staggered_rear) = incoming_block_outcome(&tuning, 40.0, true, false, false);
        assert!(!blocked_rear && !staggered_rear);
        assert!((dealt_rear - 40.0).abs() < 1e-4);

        let (dealt_power, blocked_power, staggered_power) = incoming_block_outcome(&tuning, 40.0, true, true, true);
        assert!(!blocked_power && staggered_power);
        assert!((dealt_power - 40.0).abs() < 1e-4);
    }
}
