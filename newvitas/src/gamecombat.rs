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
use fnv_combat::damage::{self, Attacker, EntryOps, HitInput, HitPart, PerkOp, Target};
use fnv_combat::data::{AmmoEffect, CombatForms, WeaponStats};
use fnv_combat::tuning::{CombatTuning, Rules};
use fnv_game::Game;
use fnv_sim::FormId;
use std::path::Path;
use std::sync::OnceLock;

/// The cooked rules and records.
pub struct CombatData {
    pub rules: Rules,
    pub tuning: CombatTuning,
    pub forms: CombatForms,
    /// Each actor base's body part data (BPTD), from `actors/gore_map.txt`; the BPTDs
    /// themselves are `forms.body_parts` (`combat/body_parts.jsonl`).
    pub body_map: std::collections::HashMap<u32, u32>,
}

static DATA: OnceLock<Option<CombatData>> = OnceLock::new();

/// The player's eye height above the feet (game units), for its chest in detection.
const PLAYER_EYE: f32 = 118.0;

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

/// What the world shows of the player for a detection round.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerSense {
    pub feet: [f32; 3],
    pub moving: bool,
    pub running: bool,
    pub sneaking: bool,
    pub swimming: bool,
    pub in_air: bool,
    pub exterior: bool,
    /// The light at the player, 0 to 100.
    pub light: f64,
    /// The loudest shot since the last round, in the game's sound values.
    pub shot: f64,
}

/// An actor that measures the player: where it stands, its eyes and the way its body faces
/// (a horizontal unit vector).
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub id: u32,
    pub feet: [f32; 3],
    pub eyes: [f32; 3],
    pub facing: [f32; 2],
    /// Nothing solid between its eyes and the player (the world's ray, or its last answer).
    pub clear: bool,
}

/// Fighters' flee checks (NVForever engine `npc_combat`, `flee_check_in` and
/// `confidence_mod`): when each checks next (game seconds) and its fight's confidence
/// modifier.
pub type FleeChecks = std::collections::HashMap<u32, (f64, f64)>;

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

/// Whether `id`, fighting the player, flees now. A cowardly one or a child flees at once;
/// another, once hurt, checks now and then (the threat ratio update time, spread) whether
/// its group's strength against the player's, or its own survival, falls below its
/// confidence with this fight's modifier (NVForever engine `npc_combat`, "Confidence: once
/// hurt, now and then"; `Game::flee_check`; the original's `CombatState::CheckShouldFlee`
/// @fnv 0x009a1380 compares the threat ratio with the confidence level). Only cowards and
/// children fled before: raiders fought to the death however outgunned.
fn flees_now(g: &mut Game, id: FormId, checks: &mut FleeChecks) -> bool {
    if g.always_flees(id) || g.never_fights(id) {
        return true;
    }
    let Some(cd) = data() else { return false };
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
            let e = (now + update * unit_of(id.0, 2), modifier);
            checks.insert(id.0, e);
            e
        }
    };
    if now < entry.0 {
        return false;
    }
    checks.insert(id.0, (now + update * unit_of(id.0, now.to_bits()), entry.1));
    let (health, full) = g.health_now_and_full(id);
    if health >= full {
        return false;
    }
    let mine = fnv_game::combat_group::Strength { health, dps: dps_of(g, cd, id) };
    g.awareness.tactics.strengths.insert(id, mine);
    let (player_health, _) = g.health_now_and_full(FormId::PLAYER_REF);
    let theirs = fnv_game::combat_group::Strength { health: player_health, dps: dps_of(g, cd, FormId::PLAYER_REF) };
    g.awareness.tactics.strengths.insert(FormId::PLAYER_REF, theirs);
    let check = g.flee_check(id, entry.1);
    if check.flees {
        crate::info!(
            "NPCs: {} flees: {} threat ratio {:.3} below its confidence {:.3} (rating {}, health {health:.0} of {full:.0})",
            g.data.name(id),
            if check.personal { "personal survival" } else { "group" },
            if check.personal { check.personal_ratio } else { check.group_ratio }.unwrap_or(0.0),
            check.threshold,
            check.rating
        );
    }
    check.flees
}

/// Reads `combat/` under the cooked folder on a thread of its own.
pub fn start_loading(cooked: &Path) {
    let dir = cooked.join("combat");
    let _ = std::thread::Builder::new().name("nv_combat".into()).stack_size(512 * 1024).spawn(move || {
        crate::cpu::pin_current_thread(1);
        let t = crate::now_us();
        let d = CombatData::load(&dir);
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

pub fn data() -> Option<&'static CombatData> {
    DATA.get()?.as_ref()
}

impl CombatData {
    fn load(dir: &Path) -> Result<CombatData, String> {
        let text = std::fs::read_to_string(dir.join("rules.json")).map_err(|e| format!("combat/rules.json: {e}"))?;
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
            let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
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
        // The projectiles and explosions (the shots that fly, `crate::projectiles`) and the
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
        let body_map = std::fs::read_to_string(dir.join("..").join("actors").join("gore_map.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (b, p) = l.split_once(' ')?;
                Some((u32::from_str_radix(b, 16).ok()?, u32::from_str_radix(p.trim(), 16).ok()?))
            })
            .collect();
        for s in &stale {
            crate::warn!("Combat rules: cooked before this build: {s} (re-cook: nvv-cooker --only weapons)");
        }
        Ok(CombatData { rules, tuning, forms, body_map })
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
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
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

/// The body part data the player's limbs follow, in either view: the human skeleton's
/// (NVForever nvf-play combat.rs `player_body_part`, `body_parts_for(PLAYER_BASE,
/// HUMAN_SKELETON)`: the first BPTD on `characters\_male\skeleton.nif` but
/// PlayerBodyPartData 0x1C).
fn human_parts(cd: &CombatData) -> Option<&fnv_combat::data::BodyPartData> {
    let id = cd.forms.body_parts_for(FormId(0x7), r"characters\_male\skeleton.nif")?;
    cd.forms.body_parts.get(&id)
}


/// `part_info` with the actor's body part data at hand.
fn part_info_in(data: Option<&fnv_combat::data::BodyPartData>, part: &str) -> PartInfo {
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

fn perk_op(op: fnv_game::perks::Op) -> PerkOp {
    use fnv_game::perks::Op;
    match op {
        Op::Set(x) => PerkOp::Set(x as f32),
        Op::Add(x) => PerkOp::Add(x as f32),
        Op::Mul(x) => PerkOp::Mul(x as f32),
        Op::Abs => PerkOp::Abs,
        Op::NegAbs => PerkOp::NegAbs,
    }
}

fn entry_ops(g: &mut Game, owner: FormId, points: &[u8], tabs: &[Option<FormId>], other: Option<FormId>) -> EntryOps {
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
fn hit_perks(g: &mut Game, attacker: FormId, weapon: FormId, target: FormId) -> (EntryOps, EntryOps) {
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
fn attacker(g: &mut Game, rules: &Rules, who: FormId, w: &WeaponStats, sneaking: bool, in_vats: bool) -> Attacker {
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
        ..d
    }
}

/// The condition (0 to 1) of the unit of `item` that `actor` uses; 1 when none.
fn item_condition(g: &Game, actor: FormId, item: FormId) -> f32 {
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
        g.combat_style(FormId(r)).map_or((1.0, 1.0), |s| s.semi_auto_delay_mult)
    }

    /// How actor `r`'s combat style keeps its range and uses cover.
    pub fn combat_tactics(&self, r: u32) -> nvv_game::tactics::Style {
        let GameLayer::Running(g, ..) = self else { return Default::default() };
        g.combat_style(FormId(r)).map_or_else(Default::default, |s| nvv_game::tactics::Style {
            range_mult: s.range_mult,
            cover_radius: s.cover_search_radius,
            cover_chance: s.take_cover_chance,
            wait: s.wait_timer,
            wait_to_fire: s.wait_to_fire_timer,
            fire: s.fire_timer,
        })
    }

    /// How actor `r`'s combat style times its blows with `weapon` (None: its body).
    pub fn melee_style(&mut self, r: u32, weapon: Option<u32>) -> nvv_game::tactics::MeleeStyle {
        use fnv_game::combat_style::{melee_attack_chance, melee_block_chance, Opponent};
        let unarmed = weapon.is_none_or(|w| self.is_unarmed(w));
        let GameLayer::Running(g, ..) = self else { return Default::default() };
        let Some(style) = g.combat_style(FormId(r)) else { return Default::default() };
        let code = if unarmed { fnv_game::actor_values::UNARMED } else { fnv_game::actor_values::MELEE_WEAPONS };
        let skill = g.actor_value_now(FormId(r), code) as f32;
        let chance = |attacking, blocking| melee_attack_chance(&style, skill, weapon.is_none(), Opponent { attacking, blocking, ..Default::default() });
        nvv_game::tactics::MeleeStyle {
            attack: [false, true].map(|a| [false, true].map(|b| chance(a, b))),
            hold: style.hold_timer,
            block: [false, true].map(|a| melee_block_chance(&style, a)),
        }
    }

    /// Weapon `weapon`'s ranges, its projectile's and its explosion's.
    pub fn weapon_reach(&self, weapon: u32) -> nvv_game::tactics::Reach {
        let (Some(cd), Some(s)) = (data(), self.weapon_stats(weapon)) else { return Default::default() };
        let chain = cd.forms.chain(FormId(weapon), None);
        let projectile = chain.as_ref().and_then(|c| c.projectile).and_then(|p| cd.forms.projectiles.get(&p));
        let blast = chain.as_ref().and_then(|c| c.explosion).and_then(|e| cd.forms.explosions.get(&e));
        nvv_game::tactics::Reach { min: s.min_range, max: s.max_range, projectile: projectile.map_or(0.0, |p| p.range), blast: blast.map_or(0.0, |e| e.radius), fixed: s.has_flag("Range - Fixed") }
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
        weapon == nvv_game::weapon::FISTS_ID || self.weapon_stats(weapon).and_then(|w| w.skill.as_deref()).is_some_and(|s| s.eq_ignore_ascii_case("Unarmed"))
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

    /// Close-quarters NPC weapon strike against the player, applying active block mitigation
    /// when `blocking && from_front`. Returns `(hit_view, blocked, staggered)`.
    #[allow(clippy::too_many_arguments)]
    /// The player's melee blow on `target`, which holds a block: mitigated as the player's
    /// own block mitigates a blow when it comes `from_front` (`incoming_block_outcome`).
    #[allow(clippy::too_many_arguments)]
    pub fn rules_hit_on_blocker(&mut self, weapon: u32, target: u32, part: &str, part_mult: f32, roll: f32, scale: f32, from_front: bool, is_power: bool) -> Option<(HitResultView, bool, bool)> {
        self.rules_hit_inner(0x14, weapon, None, target, part, part_mult, 1, false, false, roll, false, scale, true, from_front, is_power)
    }

    pub fn rules_melee_on_player(&mut self, attacker_ref: u32, weapon: u32, roll: f32, blocking: bool, from_front: bool, scale: f32) -> Option<(HitResultView, bool, bool)> {
        self.rules_hit_inner(attacker_ref, weapon, None, 0x14, "Torso", 1.0, 1, false, false, roll, false, scale, blocking, from_front, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn rules_hit_inner(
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
        let cd = data()?;
        let base_w = cd.forms.weapons.get(&FormId(weapon))?;
        // The player's weapon with its mods on (more damage, a silencer's...).
        let flags = if attacker_ref == 0x14 { self.weapon_mods_on(weapon) } else { 0 };
        let modded = (flags != 0).then(|| base_w.modded(flags));
        let w = modded.as_ref().unwrap_or(base_w);
        // The loaded ammunition's effects (AMEF: Damage, DT, DR mods) [NVForever fnv_combat
        // damage: `apply_effects` on DT and DR].
        let effects: Vec<&fnv_combat::data::AmmoEffect> = ammo
            .and_then(|a| cd.forms.ammo.get(&FormId(a)))
            .map(|a| a.effects.iter().filter_map(|e| cd.forms.ammo_effects.get(e)).collect())
            .unwrap_or_default();
        let GameLayer::Running(g, ..) = self else { return None };
        let (a_id, t_id, w_id) = (FormId(attacker_ref), FormId(target), FormId(weapon));
        let att = attacker(g, &cd.rules, a_id, w, sneak, in_vats);
        let (ap, tp) = hit_perks(g, a_id, w_id, t_id);
        let (dt, dr) = target_armor(g, &cd.forms, t_id);
        let pi = part_info(cd, g, t_id, part);
        let head = pi.head;
        let h = HitInput { weapon: w, projectiles: projectiles.max(1), condition: item_condition(g, a_id, w_id), ammo_effects: &effects, part: HitPart { damage_mult: part_mult.max(0.0), head }, power: 1.0 };
        let tg = Target { dt, dr, unaware, ..Target::default() };
        let d = damage::hit(&cd.rules, &cd.tuning, &h, &att, &tg, &ap, &tp, roll);
        let (dealt_scaled, blocked, staggered) = incoming_block_outcome(&cd.tuning, d.dealt * scale, blocking, from_front, is_power);
        let limb = pi.condition.map(|code| fnv_game::combat::LimbHit { condition: code, health_percent: pi.health_percent, damage: d.limb_damage(w.limb_dmg_mult) as f64, points: false });
        let info = fnv_game::combat::HitInfo {
            attacker: Some(a_id),
            weapon: Some(w_id),
            location: pi.location.max(0),
            critical: d.critical,
            blocking: blocked,
            sneak_attack: sneak,
            base_weapon_damage: (d.base + d.crit_bonus) as f64,
            limb,
            ..Default::default()
        };
        hit_magic(g, a_id, Some(w_id), t_id);
        let r = g.hit(t_id, dealt_scaled as f64, info);
        // An arm crippled by this hit disarms (`crate::gamedisarm`).
        if let (true, false, Some((code, _))) = (r.crippled, r.died, r.limb) {
            crate::gamedisarm::note_cripple(t_id, code);
        }
        if d.critical && !r.immune {
            crit_magic(g, base_w, a_id, t_id, r.died);
        }
        let grazed = d.dt > 0.5 && d.raw > 0.0 && d.dealt <= d.raw * (cd.tuning.dt_floor + 0.02);
        Some((HitResultView { dealt: r.dealt as f32, critical: d.critical, sneak, health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32, dt: d.dt, dr: d.dr, crippled: r.crippled, grazed }, blocked, staggered))
    }

    /// The reaction to hits that left their victims alive (`hits`: victim, attacker, where
    /// the attacker stands), as NVForever's engine runs it in its detection round
    /// (nvforever detection.rs; `fnv_game::provocation`, `crate::crime`): the victim may
    /// turn on its attacker (a grudge; on the player: an assault, a crime), is alarmed,
    /// and, as it now knows who hit it, fights them (New Vitas measures no sight, so the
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
        let player_at = position_of(g, FormId::PLAYER_REF);
        let mut out = Vec::new();
        for &(r, _) in near {
            let id = FormId(r);
            if g.is_dead(id) {
                continue;
            }
            let fights = g.awareness.actors.get(&id).is_some_and(|w| w.state.in_combat() && w.targets.contains_key(&FormId::PLAYER_REF));
            if !fights {
                continue;
            }
            let flees = fleeing.contains_key(&r) || flees_now(g, id, checks);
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
    /// detected) is added to `bands`, the changes to `log`. New Vitas measures a round's
    /// actors a few a frame and then settles it ([`GameLayer::detection_settle`]): the whole
    /// round in one frame took 12-54 ms at 500 MHz (device log 2026-12-02). The measures
    /// are kept a second (`forget_older_than`), more than a round's frames.
    pub fn detection_measure(&mut self, me: &PlayerSense, people: &[Seen], bands: &mut Vec<(u32, u8)>, log: &mut Vec<String>) {
        use fnv_game::detection::{Band, Settings, Situation};
        let GameLayer::Running(g, ..) = self else { return };
        let player = FormId::PLAYER_REF;
        let mut t = crate::now_us();
        // How the player moves, for IsSneaking, IsMoving and the round.
        g.set_motion(player, fnv_game::functions::senses::Motion {
            moving: me.moving, running: me.running, sneaking: me.sneaking, run_mode: !me.sneaking,
            swimming: me.swimming, in_air: me.in_air, ..Default::default()
        });
        let settings = Settings::read(g);
        g.detection.measures_player = true;
        g.begin_detection_round();
        let chest = [me.feet[0], me.feet[1], me.feet[2] + PLAYER_EYE * 0.75];
        let eyes = [me.feet[0], me.feet[1], me.feet[2] + PLAYER_EYE];
        t = detect_us(0, t);
        for p in people {
            let id = FormId(p.id);
            if g.is_dead(id) || g.ai_off(id) {
                continue;
            }
            let d = ((p.feet[0] - me.feet[0]).powi(2) + (p.feet[1] - me.feet[1]).powi(2) + (p.feet[2] - me.feet[2]).powi(2)).sqrt();
            let aware = g.awareness.get(id);
            let alert = aware.is_some_and(|a| a.state.in_combat());
            let busy = aware.is_some_and(|a| a.state == fnv_game::awareness::State::Combat && !a.targets.contains_key(&player));
            let clear = p.clear;
            let _ = eyes;
            let sit = Situation {
                distance: d as f64,
                exterior: me.exterior,
                line_of_sight: clear,
                in_view: fnv_game::sight::in_view(p.eyes, p.facing, chest),
                light: me.light,
                moving: me.moving,
                running: me.running,
                sneaking: me.sneaking,
                action_sound: me.shot,
                sound_cover: 0.0,
                detector_alert: alert,
                detector_asleep: g.asleep(id),
                in_combat_with_someone_else: busy,
                camera_sight: None,
            };
            t = detect_us(0, t);
            let (det, before) = g.detect(&settings, id, player, &sit);
            t = detect_us(1, t);
            g.observe_threat(id, player, &det, me.feet);
            t = detect_us(2, t);
            let band = match det.band {
                Band::Hidden => 0,
                Band::Noticed => 1,
                Band::Detected => 2,
            };
            if before.is_some_and(|b| b != det.band) {
                log.push(format!(
                    "Detection: {} has the player {} ({:.0}: sight {}, light {:.0}, sound {:.1}, visual {:.1}, sneak {:.0})",
                    g.data.name(id),
                    det.band.name(),
                    det.value,
                    if clear && sit.in_view { "yes" } else if clear { "out of view" } else { "blocked" },
                    me.light,
                    det.sound,
                    det.visual,
                    det.target_skill
                ));
            }
            bands.push((p.id, band));
        }
        g.end_detection_round();
        detect_us(0, t);
    }

    /// CombatController::IsTargetUndetectable (fallout/ai/combatcontroller.cpp,
    /// @fnv 0x009818b0) depends on the target. Reuse NVForever's pair detection
    /// and faction rules for nearby combatants. Never substitute player LOS.
    pub fn sense_fighters(&mut self, me: &PlayerSense, observers: &[Seen], nearby: &[Seen], mut clear: impl FnMut([f32; 3], [f32; 3]) -> bool) {
        use fnv_game::detection::{Settings, Situation};
        let GameLayer::Running(g, ..) = self else { return };
        let mut settings = None;
        let mut budget = 2;
        for watcher in observers {
            let id = FormId(watcher.id);
            if g.is_dead(id) || g.ai_off(id) || g.asleep(id) {
                continue;
            }
            let current = g.combat_target_of(id);
            if current == Some(FormId::PLAYER_REF) { continue; }
            let mut candidates = nearby.iter().filter_map(|other| {
                let target = FormId(other.id);
                if target == id { return None; }
                let attacking = g.awareness.get(target).is_some_and(|a| a.state.in_combat());
                if !attacking && current != Some(target) { return None; }
                let d = (0..3).map(|i| (watcher.eyes[i] - other.eyes[i]).powi(2)).sum::<f32>();
                (d < 3000.0 * 3000.0).then_some((current != Some(target), d, other))
            }).collect::<Vec<_>>();
            candidates.sort_unstable_by(|a,b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            for (_, d, other) in candidates.into_iter().take(3) {
                let target = FormId(other.id);
                if g.is_dead(target) || !g.would_attack(id, target) { continue; }
                let visible = fnv_game::sight::in_view(watcher.eyes, watcher.facing, other.eyes);
                let sit = Situation {
                    distance: d.sqrt() as f64, exterior: me.exterior,
                    line_of_sight: visible && clear(watcher.eyes, other.eyes), in_view: visible,
                    light: me.light, moving: false, running: false, sneaking: false,
                    action_sound: 0.0, sound_cover: 0.0, detector_alert: current.is_some(),
                    detector_asleep: false, in_combat_with_someone_else: current.is_some_and(|t| t != target),
                    camera_sight: None,
                };
                let settings = settings.get_or_insert_with(|| Settings::read(g));
                let (det, _) = g.detect(settings, id, target, &sit);
                g.observe_threat(id, target, &det, other.feet);
                budget -= 1;
                if budget == 0 { return; }
                break;
            }
        }
    }

    /// A detection round's end, after its measures ([`GameLayer::detection_measure`]):
    /// measures older than a second are forgotten, awareness that went unmeasured is lost;
    /// then the hits (`attacked_by`, `hurt_by`), allies, states and alarms as
    /// `react_to_hits`. A hit settles at once, on the measures already kept. Back: who
    /// fights the player among `people` and whether it flees; lines go to `log`.
    pub fn detection_settle(
        &mut self,
        people: &[Seen],
        hits: &[(u32, u32, [f32; 3])],
        checks: &mut FleeChecks,
        log: &mut Vec<String>,
    ) -> Vec<(u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let player = FormId::PLAYER_REF;
        let mut t = crate::now_us();
        g.detection.measures_player = true;
        g.begin_detection_round();
        g.detection.forget_older_than(g.time - 1.0);
        let drawn: std::collections::BTreeSet<FormId> = people.iter().map(|p| FormId(p.id)).chain([player]).collect();
        g.lose_unmeasured(&drawn);
        t = detect_us(3, t);
        g.crime_tick();
        g.end_detection_hostility();
        t = detect_us(4, t);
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
        t = detect_us(5, t);
        let allies = g.call_allies();
        t = detect_us(6, t);
        g.settle_awareness();
        t = detect_us(7, t);
        let map: std::collections::BTreeMap<FormId, [f32; 3]> = people.iter().map(|p| (FormId(p.id), p.feet)).collect();
        let alarmed = g.raise_alarms(&map);
        g.end_detection_round();
        t = detect_us(8, t);
        for c in g.awareness.take_changes() {
            if c.about == Some(player) || c.to == fnv_game::awareness::State::Combat {
                log.push(format!("Awareness: {} {} -> {}{}", g.data.name(c.actor), c.from.name(), c.to.name(), c.about.map(|a| format!(" about {}", g.data.name(a))).unwrap_or_default()));
            }
        }
        if allies > 0 || alarmed > 0 {
            log.push(format!("Detection: {allies} allies take up the fight, {alarmed} comrades alarmed"));
        }
        let player_at = position_of(g, player);
        // A confidence modifier belongs to this fight only. CombatState_CheckShouldFlee
        // (decomp src/staging/blk_009a0000_od.cpp @fnv 0x009a1380) requires
        // a target and compares the actor's own modified confidence.
        checks.retain(|&r, _| g.combat_target_of(FormId(r)) == Some(player));
        let mut out = Vec::new();
        for p in people {
            let id = FormId(p.id);
            if g.is_dead(id) {
                continue;
            }
            // Being on a target list does not mean the actor picked the player.
            if g.combat_target_of(id) != Some(player) {
                continue;
            }
            // Respect the rules engine's active flight, including ForceFlee.
            // A stale renderer flag cannot turn a new encounter into a rout.
            let flees = if let Some(f) = g.awareness.tactics.flights.get(&id) {
                if f.from != player {
                    continue;
                }
                true
            } else if flees_now(g, id, checks) {
                let Some(at) = player_at else { continue };
                g.start_flight(id, player, at);
                true
            } else {
                false
            };
            out.push((p.id, flees));
        }
        detect_us(9, t);
        out
    }

    /// Whether actor `r` is out cold (knocked out, or SetUnconscious), and whether it is
    /// getting up (its knockout's last stage, which New Vitas ends with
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

    /// The gun `r` holds, when New Vitas cooked it (`guns`: by weapon).
    pub fn equipped_gun<V>(&self, r: u32, guns: &std::collections::HashMap<u32, V>) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).and_then(|s| s.inventory.as_ref()).and_then(|inv| inv.equipped().into_iter().find(|w| guns.contains_key(&w.0))).map(|w| w.0)
    }

    /// The equipped weapon and, if it can be used in place of a close-range weapon,
    /// an explosive the actor actually carries.
    pub fn npc_gear(&self, r: u32, allow_throw: bool) -> (Option<u32>, Option<u32>) {
        let (GameLayer::Running(g, ..), Some(cd)) = (self, data()) else { return (None, None) };
        let r = FormId(r);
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

    pub fn spend_npc_throw(&mut self, actor: u32, weapon: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let actor = FormId(actor);
        !g.is_dead(actor) && matches!(g.world.remove_item(actor, FormId(weapon), 1), Ok(1))
    }

    /// `forward`: its skeleton's forward length and its target's (the player's), at scale 1.
    pub fn natural_attack(&self, r: u32, folder: Option<&str>, scale: f32, forward: Option<(f32, f32)>) -> Option<nvv_game::creature_attacks::NaturalAttack> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (damage, reach) = g.creature_attack(FormId(r))?;
        let power_chance = g.combat_style(FormId(r)).map(|s| s.power_attack_chance).filter(|c| *c > 0.0).unwrap_or(25.0) / 100.0;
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
    /// play its hit reaction (NVForever `fnv_combat::damage::staggers`, the rule its
    /// `deaths.rs` staggers NPCs by; `since_last`: seconds since its last reaction ended,
    /// negative while one plays): which one, 0 torso, 1 head, 2 and 3 the left and right
    /// arm, 4 and 5 the left and right leg.
    pub fn staggers(&mut self, target: u32, part: &str, crippled_now: bool, since_last: Option<f32>) -> Option<usize> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let t = FormId(target);
        let code = part_info(cd, g, t, part).condition;
        let part_crippled = code.is_some_and(|c| g.actor_value_now(t, c) <= 0.0);
        let torso_crippled = g.actor_value_now(t, 26) <= 0.0;
        if !fnv_combat::damage::staggers(&cd.tuning, crippled_now, part_crippled, torso_crippled, since_last) {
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
    pub fn rules_blow_on(&mut self, attacker_ref: u32, target: u32, raw: f32, part: &str) -> Option<HitResultView> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let (a_id, t_id) = (FormId(attacker_ref), FormId(target));
        let pi = part_info(cd, g, t_id, part);
        let location = pi.location.max(0);
        if g.is_dead(t_id) {
            return None;
        }
        if let Some((item, _)) = g.unarmed_effect(a_id) {
            g.apply_hit_effect(t_id, item, Some(a_id));
        }
        let (dt, dr) = target_armor(g, &cd.forms, t_id);
        let through = (raw - dt) * (1.0 - dr.clamp(0.0, cd.rules.max_armor_rating) / 100.0);
        let dealt = through.max(raw * cd.tuning.dt_floor).max(0.0);
        let limb = pi.condition.map(|code| fnv_game::combat::LimbHit { condition: code, health_percent: pi.health_percent, damage: dealt as f64, points: false });
        let info = fnv_game::combat::HitInfo { attacker: Some(a_id), location, base_weapon_damage: raw as f64, limb, ..Default::default() };
        let r = g.hit(t_id, dealt as f64, info);
        if let (true, false, Some((code, _))) = (r.crippled, r.died, r.limb) {
            crate::gamedisarm::note_cripple(t_id, code);
        }
        Some(HitResultView { dealt: r.dealt as f32, critical: false, sneak: false, health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32, dt, dr, crippled: r.crippled, grazed: false })
    }

    /// A creature's or unarmed attacker's blow of `raw` damage on the player through armour,
    /// applying active block mitigation when `blocking && from_front`.
    pub fn rules_blow_with_block(&mut self, attacker_ref: u32, raw: f32, blocking: bool, from_front: bool, is_power: bool, scale: f32) -> Option<(f32, bool, bool)> {
        let cd = data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        let (dt, dr) = target_armor(g, &cd.forms, FormId::PLAYER_REF);
        let through = (raw - dt) * (1.0 - dr.clamp(0.0, cd.rules.max_armor_rating) / 100.0);
        let dealt = through.max(raw * cd.tuning.dt_floor).max(0.0) * scale;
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
        let r = g.hit(t_id, (b.dealt * scale) as f64, info);
        if let (true, false, Some((code, _))) = (r.crippled, r.died, r.limb) {
            crate::gamedisarm::note_cripple(t_id, code);
        }
        // Knocked down [documented: the EXPL flags "Knock Down - Always" / "By Formula",
        // the Explosion Knockdown Formula, by Agility]: the game lays the actor down
        // (unconscious.md §5), shown as a knockout (`World::knockouts_frame`). Not the
        // player here (New Vitas has no knocked-down player yet).
        if let Some(x) = blast.filter(|_| t_id != FormId::PLAYER_REF && !r.died && !r.immune) {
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
    pub fn npc_cone(&mut self, actor: u32, weapon: u32) -> Option<f32> {
        let cd = data()?;
        let w = cd.forms.weapons.get(&FormId(weapon))?.clone();
        let chain = cd.forms.chain(FormId(weapon), None)?;
        let effects: Vec<&AmmoEffect> = chain.ammo_effects.iter().filter_map(|e| cd.forms.ammo_effects.get(e)).collect();
        let GameLayer::Running(g, ..) = self else { return None };
        use fnv_game::actor_values as avs;
        let a = FormId(actor);
        let skill = w.skill.as_deref().and_then(fnv_game::functions::av_by_name).map_or(0.0, |c| g.actor_value_now(a, c) as f32);
        let s = fnv_combat::spread::Stance {
            skill,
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
        let move_mult = (g.move_speed_mult(p) * g.leg_speed_mult(p)).clamp(0.25, 3.0) as f32;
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

    /// Returns a 1:1 FNV refusal message when fast travel is blocked by script override,
    /// location flags/interior, or over-encumbrance (unless the player has Long Haul).
    pub fn fast_travel_refusal(&mut self, inside: bool, world: u32) -> Option<String> {
        use crate::gamewords::said;
        let GameLayer::Running(g, ..) = self else { return None };
        let p = FormId::PLAYER_REF;
        if g.player.fast_travel.travel_disabled {
            return Some(said(g, "sNoFastTravelScriptBlock", "Fast travel is currently unavailable from this location."));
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
            return Some(said(g, "sNoFastTravelOverencumbered", "You are over-encumbered and cannot fast travel."));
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

/// Where a reference is in NVForever's world.
fn position_of(g: &fnv_game::Game<'static>, r: FormId) -> Option<[f32; 3]> {
    g.world.peek(r).map(|s| s.pos)
}

#[cfg(test)]
mod tests {
    use super::*;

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
