//! The game's hit and combat-style rules on the cooked combat data, free of the Vita
//! runtime so host tests run the same code (`crates/nvv-dialogue/tests`): the data
//! `combat/` holds, the damage of a weapon's hit and of a blow through the target's armour
//! and body part, an NPC's spread cone, combat style, melee timing and natural attack.
//! `crate::gamecombat` keeps the loaded data and wraps these for the running game.

use fnv_combat::damage::{self, Attacker, EntryOps, HitInput, HitPart, PerkOp, Target};
use fnv_combat::data::{AmmoEffect, CombatForms, WeaponStats};
use fnv_combat::tuning::{CombatTuning, Rules};
use fnv_game::Game;
use fnv_sim::FormId;
use std::path::Path;

/// The cooked rules and records.
pub struct CombatData {
    pub rules: Rules,
    pub tuning: CombatTuning,
    pub forms: CombatForms,
    /// Each actor base's body part data (BPTD), from `actors/gore_map.txt`; the BPTDs
    /// themselves are `forms.body_parts` (`combat/body_parts.jsonl`).
    pub body_map: std::collections::HashMap<u32, u32>,
    /// The player's body part data ([`human_parts`]), found once: every pellet asks for it.
    human: Option<FormId>,
}

impl CombatData {
    /// Reads `combat/` (`dir`); back: the data and notes on what was cooked before this
    /// build (fields defaulted, lines left out).
    pub fn load(dir: &Path) -> Result<(CombatData, Vec<String>), String> {
        let text = nvv_cooked::files::read_to_string(dir.join("rules.json")).map_err(|e| format!("combat/rules.json: {e}"))?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        // A field NVForever added after the data was cooked takes its default, so a newer
        // build still reads older data (a missing `grenade_roll_friction` once left the
        // whole fight without rules: no blast hurt anyone, 2026-12-02). Each file and each
        // line goes through `tolerant`; a line that still cannot be read is left out and
        // counted, never the whole file.
        let mut stale: Vec<String> = Vec::new();
        let rules: Rules = tolerant(&v["rules"], || Rules::defaults()).map_err(|e| format!("rules: {e}"))?;
        let tuning: CombatTuning = tolerant(&v["tuning"], CombatTuning::default).map_err(|e| format!("tuning: {e}"))?;
        for (name, x) in [("rules", &v["rules"]), ("tuning", &v["tuning"])] {
            if let Some(missing) = missing_field(x, name == "rules") {
                stale.push(format!("rules.json {name}: `{missing}` defaulted"));
            }
        }
        fn lines<T: serde::Serialize + serde::de::DeserializeOwned + Default>(path: &Path, stale: &mut Vec<String>) -> Result<Vec<(FormId, T)>, String> {
            let text = nvv_cooked::files::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut out = Vec::new();
            let (mut defaulted, mut dropped) = (0, 0);
            for l in text.lines() {
                let Some((id, json)) = l.split_once(' ') else { continue };
                let Ok(id) = u32::from_str_radix(id, 16) else { continue };
                if let Ok(x) = serde_json::from_str(json) {
                    out.push((FormId(id), x));
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(json).map_err(|e| e.to_string()).and_then(|v| tolerant(&v, T::default)) {
                    Ok(x) => {
                        defaulted += 1;
                        out.push((FormId(id), x));
                    }
                    Err(_) => dropped += 1,
                }
            }
            if defaulted + dropped > 0 {
                let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                stale.push(format!("{name}: {defaulted} lines with new fields defaulted, {dropped} unreadable left out"));
            }
            Ok(out)
        }
        let mut forms = CombatForms::default();
        forms.weapons = lines(&dir.join("weapons.jsonl"), &mut stale)?.into_iter().collect();
        forms.armor = lines(&dir.join("armor.jsonl"), &mut stale)?.into_iter().collect();
        forms.ammo = lines(&dir.join("ammo.jsonl"), &mut stale)?.into_iter().collect();
        if let Ok(e) = lines(&dir.join("ammo_effects.jsonl"), &mut stale) {
            forms.ammo_effects = e.into_iter().collect();
        }
        // The projectiles and explosions (the shots that fly, `newvitas` `projectiles`) and the
        // form lists (a weapon's ammunition list); cooked since 2026-11-29, so not required.
        if let Ok(p) = lines(&dir.join("projectiles.jsonl"), &mut stale) {
            forms.projectiles = p.into_iter().collect();
        }
        if let Ok(e) = lines(&dir.join("explosions.jsonl"), &mut stale) {
            forms.explosions = e.into_iter().collect();
        }
        if let Ok(l) = lines_plain(&dir.join("form_lists.jsonl")) {
            forms.form_lists = l.into_iter().collect();
        }
        // The body part data: which part a hit is on, its limb and its share of health
        // (`part_info`); without them hits keep the names' old reading.
        if let Ok(b) = lines_plain(&dir.join("body_parts.jsonl")) {
            forms.body_parts = b.into_iter().collect();
        }
        let body_map = nvv_cooked::files::read_to_string(dir.join("..").join("actors").join("gore_map.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (b, p) = l.split_once(' ')?;
                Some((u32::from_str_radix(b, 16).ok()?, u32::from_str_radix(p.trim(), 16).ok()?))
            })
            .collect();
        let human = forms.body_parts_for(FormId(0x7), r"characters\_male\skeleton.nif");
        Ok((CombatData { rules, tuning, forms, body_map, human }, stale))
    }
}

/// `cooked` read as a `T`; where that fails (a field the cooked data does not have yet),
/// the fields it has laid over `default()`'s.
fn tolerant<T: serde::Serialize + serde::de::DeserializeOwned>(cooked: &serde_json::Value, default: impl FnOnce() -> T) -> Result<T, String> {
    if let Ok(x) = serde_json::from_value(cooked.clone()) {
        return Ok(x);
    }
    let mut v = serde_json::to_value(default()).map_err(|e| e.to_string())?;
    match (v.as_object_mut(), cooked.as_object()) {
        (Some(base), Some(over)) => {
            for (k, x) in over {
                base.insert(k.clone(), x.clone());
            }
        }
        _ => return Err("not an object".into()),
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// The first field `cooked` lacks for its type (rules or tuning), for the log.
fn missing_field(cooked: &serde_json::Value, rules: bool) -> Option<String> {
    let e = if rules { serde_json::from_value::<Rules>(cooked.clone()).err() } else { serde_json::from_value::<CombatTuning>(cooked.clone()).err() }?;
    let m = e.to_string();
    Some(m.split('`').nth(1).unwrap_or(&m).to_string())
}

/// `<id> <json>` lines of a type without defaults (the form lists), each read or left out.
fn lines_plain<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<(FormId, T)>, String> {
    let text = nvv_cooked::files::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let (id, json) = l.split_once(' ')?;
            Some((FormId(u32::from_str_radix(id, 16).ok()?), serde_json::from_str(json).ok()?))
        })
        .collect())
}

/// Limb condition actor values [documented: GECK wiki Actor Value Codes, 25 Perception
/// Condition … 31 Brain Condition] by a body part's name (the BPTD part names of the
/// human body: Head, Torso, Left Arm …) [hypothesis: the name stands for the part's
/// condition value; creatures' names fall to the nearest].
pub fn limb_condition(part: &str) -> Option<u16> {
    let p = part.to_ascii_lowercase();
    Some(if p.contains("head") {
        25
    } else if p.contains("torso") || p.contains("body") {
        26
    } else if p.contains("left") && (p.contains("arm") || p.contains("hand") || p.contains("fore")) {
        27
    } else if p.contains("right") && (p.contains("arm") || p.contains("hand") || p.contains("fore")) {
        28
    } else if p.contains("left") && (p.contains("leg") || p.contains("foot") || p.contains("hind")) {
        29
    } else if p.contains("right") && (p.contains("leg") || p.contains("foot") || p.contains("hind")) {
        30
    } else if p.contains("brain") {
        31
    } else {
        return None;
    })
}

/// What a hit on a named body part is to the rules: the limb condition it lowers, the
/// part's share of the actor's health that condition stands for (percent), whether it is a
/// head, and its location as GetHitLocation numbers it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartInfo {
    pub condition: Option<u16>,
    pub health_percent: f64,
    pub head: bool,
    pub location: i32,
}

/// The part called `part` (as the cooked body part files name it: the BPTD part's name,
/// `_` for spaces, in the install's language) of `target`'s body part data. Read from the
/// part's own actor value, health percent and part type, so a translated install (the
/// Russian names the parts "Левая нога") cripples as the English one; a name its data does
/// not have (the player's "Torso", a creature without data) keeps the English reading with
/// the whole health as the pool.
// CombatFormulas::CalcTargetedLimbDamage (@fnv 0x00647a30, decomp staging/blk_00640000_od.cpp):
// a part's damage is the hit's / (part health percent x 0.01 x max Health) x 100, and
// Actor::HitMe (@fnv 0x0089a760, fallout/ai/actor.cpp) takes it off the part's limb actor
// value; NVForever nvf-play combat.rs `limb_hit` (health_percent from the BPTD part).
pub fn part_info(cd: &CombatData, g: &Game, target: FormId, part: &str) -> PartInfo {
    let data = if target == FormId::PLAYER_REF {
        human_parts(cd)
    } else {
        g.world.peek(target).and_then(|s| cd.body_map.get(&s.base.0)).and_then(|d| cd.forms.body_parts.get(&FormId(*d)))
    };
    part_info_in(data, part)
}

/// The bone V.A.T.S. aims at for part `part` of `target`'s body (BPTD `BPNT`), where the data
/// names one.
pub fn part_target(cd: &'static CombatData, g: &Game, target: FormId, part: &str) -> Option<&'static str> {
    let data = g.world.peek(target).and_then(|s| cd.body_map.get(&s.base.0)).and_then(|d| cd.forms.body_parts.get(&FormId(*d)))?;
    let p = &data.parts[nvv_game::gore::part_named(data, part)?];
    p.vats_target.as_deref().filter(|t| !t.is_empty())
}

/// The name of the part of `target`'s body whose condition is `condition`, from its body
/// part data.
pub fn limb_name(g: &Game, target: FormId, condition: u16) -> Option<String> {
    let cd = crate::gamecombat::data()?;
    let data = g.world.peek(target).and_then(|s| cd.body_map.get(&s.base.0)).and_then(|d| cd.forms.body_parts.get(&FormId(*d)))?;
    let part = data.parts.iter().find(|p| p.actor_value.as_deref().and_then(fnv_game::combat::limb_condition) == Some(condition))?;
    part.name.clone().filter(|n| !n.trim().is_empty())
}

/// What a blast that dealt `damage` does to each limb of `target`'s body part data
/// [NVForever nvf-play combat.rs `blast_limb_hits`].
pub fn blast_limbs_of(cd: &CombatData, g: &Game, target: FormId, damage: f64) -> Vec<fnv_game::combat::LimbHit> {
    let data = if target == FormId::PLAYER_REF {
        human_parts(cd)
    } else {
        g.world.peek(target).and_then(|s| cd.body_map.get(&s.base.0)).and_then(|d| cd.forms.body_parts.get(&FormId(*d)))
    };
    let conditions: Vec<u16> = data.iter().flat_map(|d| d.parts.iter()).filter_map(|p| p.actor_value.as_deref().and_then(fnv_game::combat::limb_condition)).collect();
    fnv_game::combat::blast_limb_shares(&conditions, damage)
}

/// The body part data the player's limbs follow, in either view: the human skeleton's
/// (NVForever nvf-play combat.rs `player_body_part`, `body_parts_for(PLAYER_BASE,
/// HUMAN_SKELETON)`: the first BPTD on `characters\_male\skeleton.nif` but
/// PlayerBodyPartData 0x1C).
pub fn human_parts(cd: &CombatData) -> Option<&fnv_combat::data::BodyPartData> {
    cd.forms.body_parts.get(&cd.human?)
}


/// `part_info` with the actor's body part data at hand.
pub fn part_info_in(data: Option<&fnv_combat::data::BodyPartData>, part: &str) -> PartInfo {
    let found = data.and_then(|d| Some(&d.parts[nvv_game::gore::part_named(d, part)?]));
    match found {
        Some(p) => PartInfo {
            condition: p.actor_value.as_deref().and_then(fnv_game::combat::limb_condition),
            health_percent: p.health_percent as f64,
            head: p.limb() == fnv_combat::data::Limb::Head,
            location: p.location(),
        },
        None => {
            let head = part.to_ascii_lowercase().contains("head");
            PartInfo { condition: limb_condition(part), health_percent: 100.0, head, location: if head { 1 } else { 0 } }
        }
    }
}

/// Applies frontal melee/unarmed block mitigation using `fnv_combat::damage::against_block`.
/// Returns `(damage_after, blocked, staggered)`.
pub fn incoming_block_outcome(tuning: &CombatTuning, dealt: f32, blocking: bool, from_front: bool, is_power: bool) -> (f32, bool, bool) {
    if blocking && from_front {
        let (after, staggered) = damage::against_block(tuning, dealt, is_power);
        (after, !staggered, staggered)
    } else {
        (dealt, false, false)
    }
}

/// A hit worked out by the game's rules.
#[derive(Clone, Debug)]
pub struct HitResultView {
    pub dealt: f32,
    pub critical: bool,
    pub sneak: bool,
    pub health: f32,
    pub max: f32,
    pub died: bool,
    pub xp: f32,
    pub dt: f32,
    pub dr: f32,
    pub crippled: bool,
    pub grazed: bool,
}

/// Set as the player's armour stops a blow, for the HUD's shield.
static PLAYER_SHIELDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the player's armour stopped a blow since the last call.
pub fn player_shielded() -> bool {
    PLAYER_SHIELDED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

pub fn perk_op(op: fnv_game::perks::Op) -> PerkOp {
    use fnv_game::perks::Op;
    match op {
        Op::Set(x) => PerkOp::Set(x as f32),
        Op::Add(x) => PerkOp::Add(x as f32),
        Op::Mul(x) => PerkOp::Mul(x as f32),
        Op::Abs => PerkOp::Abs,
        Op::NegAbs => PerkOp::NegAbs,
    }
}

pub fn entry_ops(g: &mut Game, owner: FormId, points: &[u8], tabs: &[Option<FormId>], other: Option<FormId>) -> EntryOps {
    let mut out = EntryOps::default();
    for &point in points {
        for (perk, op) in g.entry_ops(owner, point, tabs, other) {
            out.0.push((point, perk_op(op), g.data.name(perk)));
        }
    }
    out
}

/// The perk entries of one hit (only the player and its teammates hold perks), as
/// NVForever's engine reads them (`hit_perks`).
pub fn hit_perks(g: &mut Game, attacker: FormId, weapon: FormId, target: FormId) -> (EntryOps, EntryOps) {
    use fnv_game::perks as p;
    let holds = |g: &Game, r: FormId| r == FormId::PLAYER_REF || g.is_teammate(r);
    if !holds(g, attacker) && !holds(g, target) {
        return Default::default();
    }
    let mine = [p::CALCULATE_WEAPON_DAMAGE, p::CALCULATE_MY_CRITICAL_HIT_CHANCE, p::CALCULATE_MY_CRITICAL_HIT_DAMAGE, p::MODIFY_DAMAGE_THRESHOLD_ATTACKER];
    let a = entry_ops(g, attacker, &mine, &[Some(weapon), Some(target)], Some(target));
    let mut t = entry_ops(g, target, &[p::MODIFY_ENEMY_CRITICAL_HIT_CHANCE], &[Some(weapon), Some(attacker)], Some(attacker));
    t.0.extend(entry_ops(g, target, &[p::MODIFY_DAMAGE_THRESHOLD_DEFENDER], &[Some(attacker), Some(weapon)], Some(attacker)).0);
    (a, t)
}

/// The attacker's side of the damage formula (NVForever's `attacker`).
pub fn attacker(g: &mut Game, rules: &Rules, who: FormId, w: &WeaponStats, sneaking: bool, in_vats: bool) -> Attacker {
    use fnv_game::actor_values as avs;
    let d = Attacker::default();
    let mut av = |code: u16| g.actor_value_now(who, code) as f32;
    let (left, right) = (av(fnv_game::combat::LEFT_ARM) <= 0.0, av(fnv_game::combat::RIGHT_ARM) <= 0.0);
    let (strength, luck, unarmed_skill) = (av(avs::STRENGTH), av(avs::LUCK), av(avs::UNARMED));
    let skill = w.skill.as_deref().and_then(fnv_game::functions::av_by_name).map_or(d.skill, &mut av);
    let melee = damage::melee_damage_av(rules, strength);
    let unarmed = damage::unarmed_damage_av(rules, unarmed_skill);
    let crit = rules.crit_luck_base + rules.crit_luck_mult * luck;
    let (melee_av, unarmed_av, crit_av) = (av(avs::MELEE_DAMAGE), av(avs::UNARMED_DAMAGE), av(avs::CRITICAL_CHANCE));
    Attacker {
        skill,
        strength,
        luck,
        unarmed_skill,
        melee_damage_bonus: (melee_av - melee).max(0.0),
        unarmed_damage_bonus: (unarmed_av - unarmed).max(0.0),
        crit_chance_bonus: (crit_av - crit).max(0.0),
        arm_condition: damage::arm_condition(w, left, right),
        sneaking,
        in_vats,
        // Companion Nerve [NVForever nvf-play combat.rs `companion_nerve`].
        nerve: g.companion_nerve(who) as f32,
        ..d
    }
}

/// The condition (0 to 1) of the unit of `item` that `actor` uses; 1 when none.
pub fn item_condition(g: &Game, actor: FormId, item: FormId) -> f32 {
    g.world.peek(actor).and_then(|s| s.inventory.as_ref()).and_then(|i| i.condition_in_use(item)).unwrap_or(1.0)
}

/// The DT and DR (percent) of what `target` wears, each piece at its condition, plus its
/// own Damage Threshold and Damage Resistance (NVForever's `target_armor`).
pub fn target_armor(g: &mut Game, forms: &CombatForms, target: FormId) -> (f32, f32) {
    let dressed = if target == FormId::PLAYER_REF { None } else { g.world.equipment(target) };
    let worn: Vec<(FormId, f32)> = match g.world.inventory_mut(target) {
        Ok(inv) => {
            let items: Vec<FormId> = match dressed {
                Some(d) => d,
                None if target == FormId::PLAYER_REF => inv.equipped(),
                None => inv.iter().filter(|(_, n)| *n > 0).map(|(id, _)| id).collect(),
            };
            forms.worn_armor(items).into_iter().map(|id| (id, inv.condition_in_use(id).unwrap_or(1.0))).collect()
        }
        Err(_) => Vec::new(),
    };
    let (dt, dr) = forms.armor_values_worn(&worn);
    let own_dt = g.actor_value_now(target, 76) as f32;
    let own_dr = g.actor_value_now(target, 18) as f32;
    (dt + own_dt, dr + own_dr)
}

/// Health points a hit costs the armour it struck: `fDamageToArmorPercentage` of what the
/// armour took off it, by its resistance and by its threshold (of the threshold no more
/// than the hit still had over its least damage); nothing on a critical hit. HitData::
/// ReduceDamage @fnv 0x009b5a30 (staging/blk_009a0000_od.cpp) with CombatFormulas::
/// CalcDamageToArmor @fnv 0x006462e0 (fallout_shared/combatformulas.cpp). `raw`: the
/// projectile's damage before armour, `through`: what got past it, before the part's
/// multiplier. [hypothesis: the threshold's share is the same setting; its symbol there
/// has no name.]
pub fn armor_points(rules: &Rules, tuning: &CombatTuning, raw: f32, through: f32, dt: f32, dr: f32, critical: bool) -> f32 {
    if critical || raw <= 0.0 {
        return 0.0;
    }
    let by_rating = raw * dr.clamp(0.0, rules.max_armor_rating) / 100.0;
    let by_threshold = dt.max(0.0).min(through - raw * tuning.dt_floor);
    ((by_rating + by_threshold) * rules.damage_to_armor_percentage).max(0.0)
}

/// The player's armour struck by a hit wears by `points` (Actor::HitMe @fnv 0x0089a760,
/// fallout/ai/actor.cpp: the player's only, alive): one piece, on the head what is worn in
/// the head's slot, else the hair's; anywhere else what is worn on the upper body
/// (Actor::GetRandomWornArmor @fnv 0x0089d8b0). Its Modify Item Damage perks count
/// (Actor::DamageEquipment @fnv 0x00891360).
pub fn wear_player_armor(forms: &CombatForms, g: &mut Game, points: f32, head: bool) {
    let player = FormId::PLAYER_REF;
    if points <= 0.0 || g.is_dead(player) {
        return;
    }
    let Ok(inv) = g.world.inventory_mut(player) else { return };
    let worn = inv.equipped();
    let slots: &[u32] = if head { &[1, 1 << 1] } else { &[1 << 2] };
    let Some(item) = slots.iter().find_map(|bit| worn.iter().copied().find(|i| forms.armor.get(i).is_some_and(|a| a.slots & bit != 0))) else { return };
    let mut points = f64::from(points);
    for (_, op) in g.entry_ops(player, fnv_game::perks::MODIFY_ITEM_DAMAGE, &[Some(item)], None) {
        points = op.apply(points);
    }
    let health = forms.item_health(item);
    let Ok(inv) = g.world.inventory_mut(player) else { return };
    if let Some(wear) = fnv_combat::condition::wear_item(inv, item, points.max(0.0) as f32, health) {
        crate::gamecombat::gear_note(g, &wear, false);
    }
}

/// One weapon hit for [`weapon_hit`]: who, with what, on which part, and how.
#[derive(Clone, Copy, Debug)]
pub struct Hit<'a> {
    pub attacker: u32,
    pub weapon: u32,
    /// The weapon's mods on (the player's; 0 for an NPC's).
    pub mods: u8,
    /// Explicit ammunition wins. An NPC without an override uses its weapon and inventory.
    pub ammo: Option<u32>,
    pub target: u32,
    pub part: &'a str,
    pub part_mult: f32,
    pub projectiles: u32,
    pub sneak: bool,
    pub in_vats: bool,
    pub roll: f32,
    pub unaware: bool,
    pub scale: f32,
    pub blocking: bool,
    pub from_front: bool,
    pub is_power: bool,
}

/// What a hit did: what the game shows of it, whether a block took it or broke, whether
/// the target is immune to its critical effect and the arm it crippled (a disarm).
#[derive(Clone, Debug)]
pub struct Dealt {
    pub view: HitResultView,
    pub blocked: bool,
    pub staggered: bool,
    pub immune: bool,
    pub crippled_arm: Option<u16>,
}

/// staging/blk_00520000_od.cpp TESObjectWEAP::GetCurrentAmmo @fnv 0x00525980
/// checks the holder before falling back to the weapon. Use NVForever's
/// ammo_in_use order for an NPC without explicit loaded ammo. Player shots
/// retain the ammo captured when fired, including a shot of the last round.
pub(crate) fn shot_effects<'a>(
    forms: &'a CombatForms,
    game: &mut Game,
    actor: FormId,
    weapon: FormId,
    loaded: Option<u32>,
) -> Vec<&'a AmmoEffect> {
    let ammo = loaded.map(FormId).or_else(|| {
        forms.ammo_for(weapon, |ammo| {
            actor != FormId::PLAYER_REF && game.world.item_count(actor, ammo).is_ok_and(|n| n > 0)
        })
    });
    let Some(round) = ammo.and_then(|id| forms.ammo.get(&id)) else { return Vec::new() };
    round.effects.iter().filter_map(|id| forms.ammo_effects.get(id)).collect()
}

/// A weapon's hit through the game's damage formula (skill, condition, criticals, the loaded
/// ammunition's effects, DT and DR of the target's armour, the body part, perks) dealt
/// through NVForever's `Game::hit`, after `magic` puts on what the hit carries
/// [NVForever engine/nvf-play/src/combat.rs; fnv_combat::damage::hit].
pub fn weapon_hit(cd: &CombatData, g: &mut Game, h: &Hit, magic: &mut dyn FnMut(&mut Game)) -> Option<Dealt> {
    volley_hit(cd, g, h, &mut None, magic)
}

/// [`weapon_hit`] by one pellet of a shot: the shooter's side of the formula (`by`) is
/// worked out for the first pellet and serves the others, which left the same barrel at the
/// same moment.
pub fn volley_hit(cd: &CombatData, g: &mut Game, h: &Hit, by: &mut Option<Attacker>, magic: &mut dyn FnMut(&mut Game)) -> Option<Dealt> {
    let base_w = cd.forms.weapons.get(&FormId(h.weapon))?;
    let modded = (h.mods != 0).then(|| base_w.modded(h.mods));
    let w = modded.as_ref().unwrap_or(base_w);
    // The loaded ammunition's effects (AMEF: Damage, DT, DR mods) [NVForever fnv_combat
    // damage: `apply_effects` on DT and DR].
    let effects = shot_effects(&cd.forms, g, FormId(h.attacker), FormId(h.weapon), h.ammo);
    let (a_id, t_id, w_id) = (FormId(h.attacker), FormId(h.target), FormId(h.weapon));
    let att = &*by.get_or_insert_with(|| attacker(g, &cd.rules, a_id, w, h.sneak, h.in_vats));
    let (ap, tp) = hit_perks(g, a_id, w_id, t_id);
    let (dt, dr) = target_armor(g, &cd.forms, t_id);
    let pi = part_info(cd, g, t_id, h.part);
    // Another's power attack (fDamagePowerAttackStandBonus); the player's own comes with
    // `scale`, by the way it moved.
    let power = if h.is_power && a_id != FormId::PLAYER_REF { cd.rules.power_attack_stand } else { 1.0 };
    let input = HitInput { weapon: w, projectiles: h.projectiles.max(1), condition: item_condition(g, a_id, w_id), ammo_effects: &effects, part: HitPart { damage_mult: h.part_mult.max(0.0), head: pi.head }, power };
    let resist = damage::resistance_of(w).and_then(fnv_game::functions::av_by_name).map_or(0.0, |code| g.actor_value_now(t_id, code) as f32);
    let tg = Target { dt, dr, resist, nerve: g.companion_nerve(t_id) as f32, unaware: h.unaware, ..Target::default() };
    let d = damage::hit(&cd.rules, &cd.tuning, &input, att, &tg, &ap, &tp, h.roll);
    let (dealt_scaled, blocked, staggered) = incoming_block_outcome(&cd.tuning, d.dealt * h.scale, h.blocking, h.from_front, h.is_power);
    // The ammunition's Fatigue Mod (the bean bag's 250) [NVForever nvf-play combat.rs,
    // docs/spec-notes/logic-fields.md §3].
    let fatigue = damage::apply_effects(0.0, &effects, "Fatigue Mod").max(0.0);
    let limb = pi.condition.map(|code| fnv_game::combat::LimbHit { condition: code, health_percent: pi.health_percent, damage: d.limb_damage(w.limb_dmg_mult) as f64, points: false });
    let info = fnv_game::combat::HitInfo {
        attacker: Some(a_id),
        weapon: Some(w_id),
        location: pi.location.max(0),
        critical: d.critical,
        blocking: blocked,
        sneak_attack: h.sneak,
        base_weapon_damage: (d.base + d.crit_bonus) as f64,
        fatigue_damage: fatigue as f64,
        limb,
        ..Default::default()
    };
    magic(g);
    if t_id == FormId::PLAYER_REF {
        let points = armor_points(&cd.rules, &cd.tuning, d.raw, d.dealt / d.part_mult.max(0.01), d.dt, d.dr, d.critical);
        wear_player_armor(&cd.forms, g, points, pi.head);
    }
    let r = g.hit(t_id, dealt_scaled as f64, info);
    if fatigue > 0.0 && !r.immune && !r.died {
        g.damage_fatigue(t_id, fatigue as f64);
    }
    // Words about armour that held, or did not.
    g.armour_lines(Some(a_id), t_id, d.raw as f64, d.dt as f64, d.dealt as f64, cd.tuning.dt_floor as f64);
    let grazed = d.dt > 0.5 && d.raw > 0.0 && d.dealt <= d.raw * (cd.tuning.dt_floor + 0.02);
    if grazed && t_id == FormId::PLAYER_REF {
        PLAYER_SHIELDED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let view = HitResultView { dealt: r.dealt as f32, critical: d.critical, sneak: h.sneak, health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32, dt: d.dt, dr: d.dr, crippled: r.crippled, grazed };
    Some(Dealt { view, blocked, staggered, immune: r.immune, crippled_arm: r.limb.filter(|_| r.crippled).map(|(code, _)| code) })
}

/// A blow of `raw` damage (a creature's bite, an unarmed strike) by `attacker_ref` on actor
/// `target`, through its armour (DT, DR, the floor), dealt through NVForever at body part
/// `part` so its death and lost limb are the game's [NVForever combat-rules.md;
/// dismemberment.md §2]. The attacker's unarmed effect rides with it as on the player.
pub fn blow_on(cd: &CombatData, g: &mut Game, attacker_ref: u32, target: u32, raw: f32, part: &str, frontal_block: bool, power: bool) -> Option<Dealt> {
    let (a_id, t_id) = (FormId(attacker_ref), FormId(target));
    let pi = part_info(cd, g, t_id, part);
    let location = pi.location.max(0);
    if g.is_dead(t_id) {
        return None;
    }
    if !frontal_block || power {
        if let Some((item, _)) = g.unarmed_effect(a_id) {
            g.apply_hit_effect(t_id, item, Some(a_id));
        }
    }
    let (dt, dr) = target_armor(g, &cd.forms, t_id);
    let through = (raw - dt) * (1.0 - dr.clamp(0.0, cd.rules.max_armor_rating) / 100.0);
    let dealt = through.max(raw * cd.tuning.dt_floor).max(0.0);
    let (dealt, _, _) = incoming_block_outcome(&cd.tuning, dealt, frontal_block, frontal_block, power);
    let limb = pi.condition.map(|code| fnv_game::combat::LimbHit { condition: code, health_percent: pi.health_percent, damage: dealt as f64, points: false });
    let info = fnv_game::combat::HitInfo { attacker: Some(a_id), location, base_weapon_damage: raw as f64, limb, ..Default::default() };
    let r = g.hit(t_id, dealt as f64, info);
    let view = HitResultView { dealt: r.dealt as f32, critical: false, sneak: false, health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32, dt, dr, crippled: r.crippled, grazed: false };
    Some(Dealt { view, blocked: false, staggered: false, immune: r.immune, crippled_arm: r.limb.filter(|_| r.crippled).map(|(code, _)| code) })
}

/// The spread cone (half-angle, degrees) of `actor` firing `weapon` standing, not aiming
/// down its sights: the gun spread formula with its skill, Strength and limbs, as the
/// player's (NVForever fnv_combat::spread).
pub fn npc_cone(cd: &CombatData, g: &mut Game, actor: u32, weapon: u32, aiming: bool) -> Option<f32> {
    let w = cd.forms.weapons.get(&FormId(weapon))?.clone();
    let effects = shot_effects(&cd.forms, g, FormId(actor), FormId(weapon), None);
    use fnv_game::actor_values as avs;
    let a = FormId(actor);
    let skill = w.skill.as_deref().and_then(fnv_game::functions::av_by_name).map_or(0.0, |c| g.actor_value_now(a, c) as f32);
    let s = fnv_combat::spread::Stance {
        skill,
        aiming,
        strength: g.actor_value_now(a, avs::STRENGTH) as f32,
        right_arm_crippled: g.actor_value_now(a, fnv_game::combat::RIGHT_ARM) <= 0.0,
        left_arm_crippled: g.actor_value_now(a, fnv_game::combat::LEFT_ARM) <= 0.0,
        head_crippled: g.actor_value_now(a, 25) <= 0.0,
        aiming_move_divisor: 1.0,
        ..Default::default()
    };
    let spread = fnv_combat::spread::actor_spread(&cd.rules, &cd.tuning, &w, &s);
    Some(fnv_combat::spread::cone_deg(spread, 0.0, &w, &effects))
}

/// Actor `r`'s combat style's Semi-Auto Firing Delay multipliers (min, max): they scale
/// the pause after a semi-automatic shot and between bursts [NVForever `npc_combat`].
pub fn semi_auto_delay_mult(g: &Game, r: u32) -> (f32, f32) {
    g.combat_style(FormId(r)).map_or((1.0, 1.0), |s| s.semi_auto_delay_mult)
}

/// How actor `r`'s combat style keeps its range and uses cover.
pub fn combat_tactics(g: &Game, r: u32) -> nvv_game::tactics::Style {
    g.combat_style(FormId(r)).map_or_else(Default::default, |s| nvv_game::tactics::Style {
        range_mult: s.range_mult,
        cover_radius: s.cover_search_radius,
        cover_chance: s.take_cover_chance,
        wait: s.wait_timer,
        wait_to_fire: s.wait_to_fire_timer,
        fire: s.fire_timer,
    })
}

/// Whether `weapon` is fought with the Unarmed skill (the Fists, a glove, a knuckle).
pub fn is_unarmed(cd: Option<&CombatData>, weapon: u32) -> bool {
    weapon == nvv_game::weapon::FISTS_ID
        || cd.and_then(|cd| cd.forms.weapons.get(&FormId(weapon))).and_then(|w| w.skill.as_deref()).is_some_and(|s| s.eq_ignore_ascii_case("Unarmed"))
}

/// How actor `r`'s combat style times its blows with `weapon` (None: its body).
pub fn melee_style(cd: Option<&CombatData>, g: &mut Game, r: u32, weapon: Option<u32>) -> nvv_game::tactics::MeleeStyle {
    use fnv_game::combat_style::{melee_attack_chance, melee_block_chance, Opponent};
    let unarmed = weapon.is_none_or(|w| is_unarmed(cd, w));
    let Some(style) = g.combat_style(FormId(r)) else { return Default::default() };
    let code = if unarmed { fnv_game::actor_values::UNARMED } else { fnv_game::actor_values::MELEE_WEAPONS };
    let skill = g.actor_value_now(FormId(r), code) as f32;
    let chance = |attacking, blocking| melee_attack_chance(&style, skill, weapon.is_none(), Opponent { attacking, blocking, ..Default::default() });
    nvv_game::tactics::MeleeStyle {
        attack: [false, true].map(|a| [false, true].map(|b| chance(a, b))),
        hold: style.hold_timer,
        block: [false, true].map(|a| melee_block_chance(&style, a)),
        power: (style.power_attack_chance / 100.0).clamp(0.0, 1.0),
    }
}

/// Weapon `weapon`'s ranges, its projectile's and its explosion's.
pub fn weapon_reach(cd: &CombatData, weapon: u32) -> nvv_game::tactics::Reach {
    let Some(s) = cd.forms.weapons.get(&FormId(weapon)) else { return Default::default() };
    let chain = cd.forms.chain(FormId(weapon), None);
    let projectile = chain.as_ref().and_then(|c| c.projectile).and_then(|p| cd.forms.projectiles.get(&p));
    let blast = chain.as_ref().and_then(|c| c.explosion).and_then(|e| cd.forms.explosions.get(&e));
    nvv_game::tactics::Reach { min: s.min_range, max: s.max_range, projectile: projectile.map_or(0.0, |p| p.range), blast: blast.map_or(0.0, |e| e.radius), fixed: s.has_flag("Range - Fixed") }
}

/// `forward`: its skeleton's forward length and its target's (the player's), at scale 1.
pub fn natural_attack(g: &Game, r: u32, folder: Option<&str>, scale: f32, forward: Option<(f32, f32)>) -> Option<nvv_game::creature_attacks::NaturalAttack> {
    let (damage, reach) = g.creature_attack(FormId(r))?;
    // The combat style's Power Attack Chance as authored: a style that sets 0 never power
    // attacks (it became 25). 25 only without any style.
    let power_chance = g.combat_style(FormId(r)).map_or(25.0, |s| s.power_attack_chance) / 100.0;
    // The original measures melee reach between the two bodies' fronts: it strikes when
    // the distance less both forward lengths (GetDistanceBetweenFacingActors @fnv
    // 0x009a64d0, GetAttackerTargetExtentSum @fnv 0x009a6770) is within its reach, an
    // unarmed creature's own (RNAM) times its scale (CombatUtilities::GetWeaponReach
    // @fnv 0x009a69c0). Distances here are between centres, so both lengths join the reach.
    if let (Some(rnam), Some((own, theirs))) = (reach.filter(|r| *r > 0.0), forward) {
        let reach = (rnam as f32 + own) * scale.abs() + theirs;
        return Some(nvv_game::creature_attacks::NaturalAttack { damage: damage as f32, reach, power_chance: power_chance.clamp(0.0, 1.0) });
    }
    // NVForever's measured offsets from RNAM, which is the reach beyond the body.
    let body = match folder.and_then(|p| p.rsplit('\\').next()) {
        Some("nvgecko") => 66.0,
        Some("nvcazadores") => 60.0,
        Some("nightstalker") => 88.0,
        Some("radscorpion") => 124.0,
        Some("ghoul") => 42.0,
        Some("nvbighorner") => 86.0,
        Some("dog") => 62.0,
        _ => 59.0,
    };
    let reach = reach.filter(|r| *r > 0.0).map_or(96.0, |r| r as f32 + body);
    Some(nvv_game::creature_attacks::NaturalAttack { damage: damage as f32, reach: reach * scale.abs(), power_chance: power_chance.clamp(0.0, 1.0) })
}

/// Fighters' flee checks (NVForever engine `npc_combat`, `flee_check_in` and
/// `confidence_mod`): when each checks next (game seconds) and its fight's confidence
/// modifier; and its health as it reached its flee spot.
pub type FleeChecks = std::collections::HashMap<u32, (f64, f64, Option<f64>)>;

/// Whether `id`, fleeing `foe` and at its flee spot, still flees: attacked there, or
/// cornered (`foe` seen within fCombatFleeBoostConfidenceTargetRadius), its confidence
/// goes up a level for this fight; then, or once it has waited fCombatFleeWaitTime there, it
/// checks again and may turn to fight [NVForever engine/nvforever/src/npc_combat.rs, "At its
/// flee spot"; the original's flee procedure @fnv 0x0097cdb0].
pub fn still_flees(g: &mut Game, id: FormId, foe: FormId, at: [f32; 3], checks: &mut FleeChecks, log: &mut Vec<String>) -> bool {
    let Some(arrived) = g.awareness.tactics.flights.get(&id).and_then(|f| f.arrived) else { return true };
    let (health, _) = g.health_now_and_full(id);
    let Some(feet) = g.world.peek(id).map(|s| s.pos) else { return true };
    let away = (feet[0] - at[0]).hypot(feet[1] - at[1]);
    let sees = g.detection.get(id, foe).is_some_and(|d| d.band == fnv_game::detection::Band::Detected && d.seen);
    let gs = g.group_settings();
    let now = g.time;
    let entry = checks.entry(id.0).or_insert((now, 0.0, None));
    let hurt = health < *entry.2.get_or_insert(health) - 0.5;
    let cornered = sees && away <= gs.flee_boost_radius;
    if !hurt && !cornered && now - arrived < gs.flee_wait {
        return true;
    }
    entry.2 = Some(health);
    let modifier = entry.1;
    if hurt || cornered {
        g.boost_confidence(id);
    }
    let check = g.flee_check(id, modifier);
    if !check.flees {
        g.end_flight(id);
        let why = if hurt { "hurt" } else if cornered { "cornered" } else { "waited" };
        log.push(format!("NPCs: {} turns to fight again ({why} at its flee spot; confidence rating now {})", g.data.name(id), check.rating));
        return false;
    }
    if hurt || cornered {
        g.start_flight(id, foe, at);
    } else if let Some(f) = g.awareness.tactics.flights.get_mut(&id) {
        f.arrived = Some(now);
    }
    true
}

/// Seconds between two blows at attack speed 1 (NVForever engine `npc_combat::STRIKE_SECONDS`).
const STRIKE_SECONDS: f64 = 1.2;

/// A number in 0..1 from `id` and `n` (the checks' spread; a hash, so a replay is the same).
fn unit_of(id: u32, n: u64) -> f64 {
    let mut x = (u64::from(id) << 32) ^ n ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Damage per second of what `id` fights with, for the threat ratios (NVForever engine
/// `npc_combat::dps`): a gun's damage times its shots a second, a blow's damage times its
/// attack multiplier over a strike's seconds, a creature's own attack over them.
fn dps_of(g: &Game, cd: &CombatData, id: FormId) -> f64 {
    let held = g.held_weapon(id).map(|(w, _)| w);
    match held.and_then(|w| cd.forms.weapons.get(&w)) {
        Some(ws) if damage::AttackKind::of(ws) == damage::AttackKind::Gun => {
            let per_second = if ws.automatic && ws.fire_rate > 0.0 { ws.fire_rate } else if ws.attack_shots_per_sec > 0.0 { ws.attack_shots_per_sec } else { 1.0 };
            f64::from(ws.base_damage.max(0)) * f64::from(per_second)
        }
        Some(ws) => f64::from(ws.base_damage.max(0)) * f64::from(ws.attack_mult.max(0.25)) / STRIKE_SECONDS,
        None => match g.creature_attack(id) {
            Some((d, _)) => d / STRIKE_SECONDS,
            None => cd.forms.weapons.get(&FormId(nvv_game::weapon::FISTS_ID)).map_or(1.0, |ws| f64::from(ws.base_damage.max(1)) / STRIKE_SECONDS),
        },
    }
}

/// Whether `id`, fighting `foe` (the player or anyone else), flees now. A cowardly one or a child flees at once;
/// another, once hurt, checks now and then (the threat ratio update time, spread) whether
/// its group's strength against its enemy's, or its own survival, falls below its
/// confidence with this fight's modifier (NVForever engine `npc_combat`, "Confidence: once
/// hurt, now and then"; `Game::flee_check`; the original's `CombatState::CheckShouldFlee`
/// @fnv 0x009a1380 compares the threat ratio with the confidence level, whoever the target). Only cowards and
/// children fled before: raiders fought to the death however outgunned.
pub fn flees_now(cd: Option<&CombatData>, g: &mut Game, id: FormId, foe: FormId, checks: &mut FleeChecks, log: &mut Vec<String>) -> bool {
    if g.always_flees(id) || g.never_fights(id) {
        return true;
    }
    let Some(cd) = cd else { return false };
    let now = g.time;
    let update = g.threat_ratio_update_time().max(0.1);
    let entry = match checks.get(&id.0) {
        Some(&e) => e,
        None => {
            // This fight's confidence modifier, not for the foolhardy; the first check
            // within the update time [documented: GECK wiki Confidence].
            let threshold = g.confidence_threshold(id);
            let (lo, hi) = g.confidence_modifier_range();
            let modifier = if threshold > 0.0 { lo + (hi - lo) * unit_of(id.0, 1) } else { 0.0 };
            let e = (now + update * unit_of(id.0, 2), modifier, None);
            checks.insert(id.0, e);
            e
        }
    };
    if now < entry.0 {
        return false;
    }
    checks.insert(id.0, (now + update * unit_of(id.0, now.to_bits()), entry.1, None));
    let (health, full) = g.health_now_and_full(id);
    if health >= full {
        return false;
    }
    let mine = fnv_game::combat_group::Strength { health, dps: dps_of(g, cd, id) };
    g.awareness.tactics.strengths.insert(id, mine);
    let (foe_health, _) = g.health_now_and_full(foe);
    let theirs = fnv_game::combat_group::Strength { health: foe_health, dps: dps_of(g, cd, foe) };
    g.awareness.tactics.strengths.insert(foe, theirs);
    let check = g.flee_check(id, entry.1);
    if check.flees {
        log.push(format!(
            "NPCs: {} flees: {} threat ratio {:.3} below its confidence {:.3} (rating {}, health {health:.0} of {full:.0})",
            g.data.name(id),
            if check.personal { "personal survival" } else { "group" },
            if check.personal { check.personal_ratio } else { check.group_ratio }.unwrap_or(0.0),
            check.threshold,
            check.rating
        ));
    }
    check.flees
}

#[cfg(test)]
mod armour_tests {
    use super::*;

    #[test]
    fn armour_wears_by_what_it_took_off_the_hit() {
        let (mut r, t) = (Rules::defaults(), CombatTuning::default());
        r.damage_to_armor_percentage = 0.35;
        // 40 through a threshold of 10: the armour took 10.
        assert!((armor_points(&r, &t, 40.0, 30.0, 10.0, 0.0, false) - 3.5).abs() < 1e-4);
        // A resistance of 25 takes a quarter.
        assert!((armor_points(&r, &t, 40.0, 30.0, 0.0, 25.0, false) - 3.5).abs() < 1e-4);
        // A weak hit held to its least damage costs the armour nothing by its threshold.
        assert_eq!(armor_points(&r, &t, 10.0, 10.0 * t.dt_floor, 20.0, 0.0, false), 0.0);
        // Nor does a critical hit, nor any on bare skin.
        assert_eq!(armor_points(&r, &t, 40.0, 30.0, 10.0, 25.0, true), 0.0);
        assert_eq!(armor_points(&r, &t, 40.0, 40.0, 0.0, 0.0, false), 0.0);
    }
}

#[cfg(test)]
#[path = "tests/hit_cost.rs"]
mod hit_cost;
