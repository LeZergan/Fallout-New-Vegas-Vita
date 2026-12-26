//! Weapons knocked out of NPCs' hands and taken up again (NVForever crippled-limbs.md §3,
//! combat-rules.md §17, `fnv_game::rearm`):
//!
//! - **Disarmed**: a hit that cripples an arm of an actor other than the player makes it
//!   drop the weapon in its hand [observed: FalloutNV.esm MESG `HelpCrippling`, "Enemies
//!   will be disarmed at the moment their arm is crippled"]: the right arm, the left one
//!   too with a two-handed weapon, never an essential actor nor one that ignores crippled
//!   limbs (Actor::HitMe @fnv 0x0089a760, fallout/ai/actor.cpp). A weapon with "Can't Drop"
//!   stays in the hand.
//! - **Killed**: it drops the weapon in its hand (Actor::Kill @fnv 0x0089d900,
//!   iDeathDropWeaponChance), and the body's list still shows it.
//! - **Shot in the hand**: a V.A.T.S. shot at an actor's held weapon takes the hit's damage
//!   off the weapon's condition and leaves the actor unhurt; at 0 the weapon falls as a
//!   disarmed one does [NVForever: the owner's rule; New Vegas offers the weapon as a
//!   V.A.T.S. target].
//! - **Taking one up**: a disarmed actor first holds the best weapon it carries
//!   (`Game::take_up_best_carried`), else it runs for the weapon it dropped, or another
//!   lying near, stands for the pick-up, takes it (`Game::take_leg`) and holds it
//!   (`Game::take_up_fetched`).

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// Why an actor drops the weapon in its hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// This arm's condition code went to nothing.
    Arm(u16),
    Broken,
    /// A critical hit on it.
    Struck,
    Killed,
}

/// The disarms the hits of this frame caused (actor references), for the world to carry
/// out (`gamecombat::rules_hit_inner` cannot reach the world's lists).
static DISARMS: std::sync::Mutex<Vec<(u32, Why)>> = std::sync::Mutex::new(Vec::new());

pub fn forget() {
    DISARMS.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Called on a hit that crippled limb `code` of `target`: an arm of an actor other than
/// the player disarms it.
pub fn note_cripple(target: FormId, code: u16) {
    if target != FormId::PLAYER_REF && (code == fnv_game::combat::LEFT_ARM || code == fnv_game::combat::RIGHT_ARM) {
        if let Ok(mut d) = DISARMS.lock() {
            d.push((target.0, Why::Arm(code)));
        }
    }
}

/// The weapon in `target`'s hand broke from a shot at it: it falls.
pub fn note_broken(target: u32) {
    if let Ok(mut d) = DISARMS.lock() {
        d.push((target, Why::Broken));
    }
}

/// A critical hit on the weapon in `target`'s hand (Actor::HitMe @fnv 0x0089a760, its part 14).
pub fn note_struck(target: u32) {
    if let Ok(mut d) = DISARMS.lock() {
        d.push((target, Why::Struck));
    }
}

/// `target` died with a weapon in its hand.
pub fn note_killed(target: u32) {
    if let Ok(mut d) = DISARMS.lock() {
        d.push((target, Why::Killed));
    }
}

/// The disarms noted since the last call, with why.
pub fn take_disarms() -> Vec<(u32, Why)> {
    DISARMS.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
}

/// A weapon that fell from an actor's hand: the new reference lying in the world.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub reference: u32,
    pub base: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub name: String,
}

impl GameLayer {
    /// Whether `actor` lets go of `item`, the weapon in its hand, for `why` (`roll`: 0 to 1).
    pub fn lets_go(&mut self, actor: u32, item: u32, why: Why, roll: f32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let id = FormId(actor);
        let weapon = crate::gamecombat::data().and_then(|d| d.forms.weapons.get(&FormId(item)));
        // A creature's body weapon is part of it (NVForever combat-ai.md §19); fists too.
        if weapon.is_some_and(|w| w.embedded) || item == nvv_game::weapon::FISTS_ID {
            return false;
        }
        match why {
            Why::Killed => (roll * 100.0).floor() < g.world.forms.setting_f32("iDeathDropWeaponChance").unwrap_or(0.0),
            Why::Broken => true,
            Why::Struck => {
                !fnv_game::functions::essential(g, id) && (roll * 100.0).floor() < g.world.forms.setting_f32("iWeaponCriticalHitDropChance").unwrap_or(100.0)
            }
            Why::Arm(code) => {
                !fnv_game::functions::essential(g, id)
                    && g.actor_value_now(id, nvv_render::actors::IGNORE_CRIPPLED_LIMBS) <= 0.0
                    && (code == fnv_game::combat::RIGHT_ARM || !weapon.is_some_and(fnv_combat::spread::one_handed))
            }
        }
    }

    /// `actor` drops `item`, the weapon in its hand, at `at` (its hand's place), else in
    /// front of it, out of its inventory; the body's list shows it when it was `killed`.
    /// None when it can't be dropped (kept in the hand) or nothing could be dropped.
    pub fn npc_drop_weapon(&mut self, actor: u32, item: u32, at: Option<[f32; 3]>, killed: bool) -> Option<Dropped> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (actor, item) = (FormId(actor), FormId(item));
        // As the game shows it; its editor's name (Weap10mmPistol) came up on the screen for
        // the guns the dead let go of (user's playtest 2026-12-26).
        let name = g.world.forms.get(item).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(item));
        if g.world.forms.item(item).is_some_and(|it| it.cant_drop) {
            crate::info!("Disarm: {actor}'s {name} can't be dropped and stays in its hand");
            return None;
        }
        // The weapon New Vitas drew in its hand; the inventory, rolled on its own, may lack it.
        if g.world.inventory_mut(actor).is_ok_and(|i| i.count(item) == 0) {
            let _ = g.world.add_item(actor, item, 1);
        }
        let refs = match g.world.drop_equipped(actor, item) {
            Ok(r) if !r.is_empty() => r,
            _ => g.world.drop_item(actor, item, 1).ok()?,
        };
        let r = *refs.first()?;
        if let Ok(s) = g.world.get(r) {
            s.pos = at.unwrap_or(s.pos);
            s.dropped_by = killed.then_some(actor);
        }
        let s = g.world.peek(r)?;
        Some(Dropped { reference: r.0, base: item.0, pos: s.pos, rot: s.rot, name })
    }

    /// A thrown weapon (`weapon`) came down, as NVForever engine/nvf-play/src/thrown.rs
    /// `land` (combat-rules.md §11b): one that struck actor `struck` goes into its
    /// inventory (None back); else a new reference of the weapon lies at `at`, turned by
    /// `heading`, in the player's cell, to be picked up.
    pub fn thrown_lands(&mut self, weapon: u32, struck: Option<u32>, at: [f32; 3], heading: f32) -> Option<Dropped> {
        let GameLayer::Running(g, ..) = self else { return None };
        let item = FormId(weapon);
        let name = g.world.forms.get(item).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(item));
        if let Some(r) = struck {
            match g.world.add_item(FormId(r), item, 1) {
                Ok(_) => {
                    crate::info!("Thrown: {name} struck {r:08X}: it keeps it");
                    return None;
                }
                Err(e) => crate::warn!("Thrown: {name} could not go to {r:08X} ({e}); it is put down instead"),
            }
        }
        let cell = g.world.peek(FormId::PLAYER_REF).and_then(|a| a.cell);
        let rot = [0.0, 0.0, heading];
        match g.world.place(item, cell, at, rot, 1) {
            Ok(id) => Some(Dropped { reference: id.0, base: weapon, pos: at, rot, name }),
            Err(e) => {
                crate::warn!("Thrown: {name} could not be put down: {e}");
                None
            }
        }
    }

    /// A shot at the weapon in `actor`'s hand: `points` off its condition (the actor is not
    /// hurt). Its condition before and after, and whether it broke.
    pub fn npc_weapon_hit(&mut self, actor: u32, item: u32, points: f32) -> Option<(f32, f32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let data = crate::gamecombat::data()?;
        let (actor, item) = (FormId(actor), FormId(item));
        // A creature's body weapon is part of it (NVForever combat-ai.md §19).
        if data.forms.weapons.get(&item).is_some_and(|w| w.embedded) {
            return None;
        }
        if g.world.inventory_mut(actor).is_ok_and(|i| i.count(item) == 0) {
            let _ = g.world.add_item(actor, item, 1);
        }
        let health = data.forms.item_health(item);
        let w = fnv_combat::condition::wear_item(g.world.inventory_mut(actor).ok()?, item, points, health)?;
        if w.broke {
            // Its owner says WeaponBroke (NVForever combat-dialogue.md).
            g.combat_line(actor, None, "WeaponBroke");
        }
        Some((w.before, w.after, w.broke))
    }

    /// Whether `actor` takes up weapons in a fight (NPCs; super mutants among creatures).
    pub fn rearms(&self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.rearms(FormId(actor))
    }

    /// `actor` fights a target `distance` off: a weapon that does not work there gives way
    /// to one it carries that does, and a grenade launcher too close for its own blast to a
    /// blade, another gun or the fists (NVForever `fnv_game::rearm`; the original weighs its
    /// weapons for the fight and switches, CombatActionSwitchWeapon @fnv 0x0097c8e0 and
    /// CombatProcedureSwitchWeapon::Update @fnv 0x009da7c0, fallout/ai/combat).
    pub fn weapon_for_distance(&mut self, actor: u32, distance: f32) -> Option<fnv_game::rearm::RangeSwap> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.take_up_for_distance(FormId(actor), distance)
    }

    /// Whether `actor` wants its weapon out now (alarmed, fighting, its package or a script
    /// says so), and whether its package has it not shown at all while it is put away
    /// [NVForever engine alert.rs `show`; `Game::wants_weapon_out`].
    pub fn weapon_wanted(&self, actor: u32) -> (bool, bool) {
        let GameLayer::Running(g, ..) = self else { return (false, false) };
        let id = FormId(actor);
        let unequipped = !g.awareness.state(id).in_combat() && g.package_has(id, fnv_game::package::flags::WEAPONS_UNEQUIPPED);
        (g.wants_weapon_out(id), unequipped)
    }

    /// Whether `actor` fights with its fists by choice, its weapon put away.
    pub fn put_away(&self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.rearms.put_away.contains_key(&FormId(actor))
    }

    /// Those whose fight is over hold what they put away again.
    pub fn calm_put_away(&mut self) {
        let GameLayer::Running(g, ..) = self else { return };
        let over: Vec<FormId> = g.rearms.put_away.keys().copied().filter(|&a| !g.awareness.state(a).in_combat()).collect();
        for a in over {
            g.calm_rearm(a);
        }
    }

    /// `actor`, with nothing usable in its hand, holds the best weapon it carries.
    pub fn take_up_best_carried(&mut self, actor: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.take_up_best_carried(FormId(actor)).map(|w| w.0)
    }

    /// Whether weapon reference `r` (base `item`) is still lying there for `actor` to take.
    pub fn weapon_lies(&self, actor: u32, r: u32, item: u32, at: [f32; 3]) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let leg = fnv_game::rearm::Leg { from: FormId(r), item: FormId(item), take: fnv_game::rearm::Take::Ground, at };
        g.leg_open(FormId(actor), &leg)
    }

    /// `actor` stands at weapon reference `r`: it picks it up and holds it. Whether it did.
    pub fn pick_up_weapon(&mut self, actor: u32, r: u32, item: u32, at: [f32; 3]) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let leg = fnv_game::rearm::Leg { from: FormId(r), item: FormId(item), take: fnv_game::rearm::Take::Ground, at };
        if !g.take_leg(FormId(actor), &leg) {
            return false;
        }
        let _ = g.take_up_fetched(FormId(actor), FormId(item));
        true
    }

    /// Whether `actor` may take weapon reference `r` lying in the world: not flagged No AI
    /// Acquire, and unowned or its own or its faction's [NVForever `fnv_ai::rearm`].
    pub fn may_take(&self, actor: u32, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let (actor, r) = (FormId(actor), FormId(r));
        if g.world.placed.get(r).is_some_and(|p| p.no_ai_acquire()) {
            return false;
        }
        let Some(s) = g.world.peek(r) else { return false };
        let owner = s.extra.owner.or_else(|| g.world.placed.get(r).and_then(|p| p.owner));
        let base = g.world.placed.get(actor).map(|p| p.base);
        owner.is_none_or(|o| Some(o) == base || fnv_game::functions::faction_rank(g, actor, o) >= 0)
    }

    /// Whether base `item` is a weapon (not a creature's body weapon).
    pub fn is_weapon_item(&self, item: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.forms.item(FormId(item)).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon)
            && !crate::gamecombat::data().is_some_and(|d| d.forms.weapons.get(&FormId(item)).is_some_and(|w| w.embedded))
    }
}
