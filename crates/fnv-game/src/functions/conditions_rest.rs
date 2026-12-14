//! Vanilla condition functions no shipped script or condition calls, so no opcode of
//! theirs was registered before (parity tracker, `PARITY_TRACKER.md` §2): a mod's CTDA
//! or compiled script that used one read 0 as an unhandled function. Each has its
//! condition index and xEdit parameter types in the catalogue (`condition_index`,
//! `xedit_param_types`) and its opcode recorded as observed, so the parameter encoding
//! is the CTDA's and the xEdit rule's, not a guess. Behaviour from the catalogue's
//! `summary`/`notes` [documented] unless tagged otherwise.

use super::{actor, yes, Args, Ctx};
use crate::game::Game;
use fnv_script::vm::Value;
use fnv_sim::FormId;

/// FACT DATA flags bit 1, Evil (`GameData::faction_flags`).
const FACTION_EVIL: u16 = 2;

/// `GetPCIsClass class`: 1 when the player's class is `class` (condition index 129), as
/// GetIsClass on the player.
pub fn get_pc_is_class(g: &mut Game, _ctx: &Ctx, a: &Args) -> Result<Value, String> {
    yes(g.traits_class(FormId::PLAYER_REF) == Some(a.form(0)?))
}

/// `actor.SameFactionAsPC`: 1 when the caller is in any faction the player is also in
/// (condition index 133). Every faction counts, hidden ones too [hypothesis: the page
/// names no exception].
pub fn same_faction_as_pc(g: &mut Game, ctx: &Ctx, _a: &Args) -> Result<Value, String> {
    let r = ctx.subject()?;
    let mine = actor::factions_of(g, r);
    let pcs = actor::factions_of(g, FormId::PLAYER_REF);
    yes(mine.iter().any(|f| pcs.contains(f)))
}

/// `actor.SameRaceAsPC`: 1 when the caller's race is the player's (condition index 134);
/// the race now, the character creator's and AgeRace's included ([`Game::actor_race`]).
pub fn same_race_as_pc(g: &mut Game, ctx: &Ctx, _a: &Args) -> Result<Value, String> {
    let r = ctx.subject()?;
    yes(same_race(g, r, FormId::PLAYER_REF))
}

/// `actor.SameRace target`: 1 when the caller and `target` share a race (condition
/// index 43).
pub fn same_race_fn(g: &mut Game, ctx: &Ctx, a: &Args) -> Result<Value, String> {
    let r = ctx.subject()?;
    yes(same_race(g, r, a.form(0)?))
}

/// Two actors of one race; an actor without a race shares none [hypothesis].
fn same_race(g: &Game, a: FormId, b: FormId) -> bool {
    matches!((g.actor_race(a), g.actor_race(b)), (Some(x), Some(y)) if x == y)
}

/// `actor.IsActorEvil`: 1 when the caller is in one evil faction or more and in no
/// faction that is not evil; creatures are never evil, whatever their factions
/// (condition index 313) [documented: catalogue summary and notes]. An actor in no
/// faction is not evil [hypothesis: "one or more" evil factions].
pub fn is_actor_evil(g: &mut Game, ctx: &Ctx, _a: &Args) -> Result<Value, String> {
    let r = ctx.subject()?;
    yes(actor_evil(g, r))
}

/// [`is_actor_evil`]'s rule.
pub fn actor_evil(g: &Game, r: FormId) -> bool {
    if crate::nvse_nx::is_creature(g, r) != Some(false) {
        return false;
    }
    let factions = actor::factions_of(g, r);
    let evil = |f: &FormId| g.data.faction_flags.get(f).is_some_and(|x| x & FACTION_EVIL != 0);
    !factions.is_empty() && factions.iter().all(evil)
}

/// `GetTalkedToPCParam actor`: GetTalkedToPC with the actor as the parameter, not the
/// calling reference: 1 once `actor` has spoken to the player (condition index 172)
/// [documented: catalogue summary]; the same flag GetTalkedToPC reads (`misc.rs`).
pub fn get_talked_to_pc_param(g: &mut Game, _ctx: &Ctx, a: &Args) -> Result<Value, String> {
    let who = a.form(0)?;
    yes(g.extra.get(&who).is_some_and(|e| e.talked_to_pc))
}

/// `GetActorsInHigh`: how many actors are in the high process, "those in the loaded
/// interior or the loaded exterior cells around the player" (condition index 557)
/// [documented: catalogue summary]: the enabled actors `GetActorsByProcessingLevel 0`
/// lists (`nvse_gaps`), which leaves out the player [observed there: level 0 excludes
/// Player; hypothesis: that this count does too].
pub fn get_actors_in_high(g: &mut Game, _ctx: &Ctx, _a: &Args) -> Result<Value, String> {
    let n = crate::nvse_gaps::loaded_processing_actors(g).into_iter().filter(|&r| g.world.is_enabled(r).unwrap_or(false)).count();
    Ok(Value::Num(n as f64))
}

/// `actor.IsContinuingPackagePCNear`: 1 when the caller would leave its current package
/// but is held on it because the package is Continue If PC Near and the player is in its
/// cell (condition index 150) [documented: catalogue summary and notes]. Held as the
/// periodic choice holds it ([`Game::package_held`]); "would leave" is the package no
/// longer valid for it ([`Game::check_package`]: out of its schedule, its conditions
/// failing …) or its timed end due [hypothesis: the documented "even if the package
/// should have expired"; whether another package would be valid is not asked].
pub fn is_continuing_package_pc_near(g: &mut Game, ctx: &Ctx, _a: &Args) -> Result<Value, String> {
    let r = ctx.subject()?;
    if g.package_held(r) != Some("continue if PC near") {
        return yes(false);
    }
    let Some(p) = g.extra.get(&r).and_then(|e| e.current_package) else { return yes(false) };
    let now = g.world.calendar().map(|c| c.days_passed as f64).unwrap_or(0.0);
    let due = g.extra.get(&r).is_some_and(|e| e.package_ends.is_some_and(|(q, until)| q == p && now >= until));
    yes(due || g.check_package(r, p) != crate::package::PackageCheck::Valid)
}

#[cfg(test)]
#[path = "conditions_rest_tests.rs"]
mod conditions_rest_tests;
