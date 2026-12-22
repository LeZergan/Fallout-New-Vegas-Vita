//! Player actions that carry NVForever's ownership and reputation consequences.

use fnv_game::game::ActMode;
use fnv_game::trace::EventKind;
use fnv_game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

pub fn activate(g: &mut Game, target: FormId) -> Result<serde_json::Value, String> {
    // Drinking from water someone owns, judged before the script runs (the Kings' valve gives
    // itself back after a paid drink) [NVForever nvf-play script.rs; crime-karma.md §3.8].
    if let Some(o) = g.player_drinks_owned_water(target) {
        crate::info!("Crime: the player drank from {}, owned by {}", g.data.name(target), g.data.name(o.owner));
    }
    let first_event = g.events.len();
    let result = g.activate(FormId::PLAYER_REF, target, ActMode::Hand)?;
    // A scripted OnActivate can delegate to the default action. Its trace still gives
    // the pickup outcome, unlike the outer activation's "script" result.
    let taken = g.events.iter().skip(first_event).find_map(|event| match &event.kind {
        EventKind::Activated { reference, by: FormId::PLAYER_REF, outcome: Some(outcome) }
            if *reference == target && outcome["result"] == "picked_up" => {
                let item = outcome["item"].as_str()?.parse::<FormId>().ok()?;
                let count = i32::try_from(outcome["count"].as_i64()?).ok()?;
                Some((item, count))
            }
        _ => None,
    });
    if let Some((item, count)) = taken {
        g.player_stole(Some(target), None, item, count);
    }
    Ok(result)
}

/// `item` reached the player outside a script (a body, a container, a pocket, a trade, a
/// workbench): its own OnAdd block runs, once for the lot [NVForever nvf-play script.rs
/// `observe_inventory`]. The Platinum Chip taken from Benny's body moves the story on by it.
pub fn gained(g: &mut Game, item: FormId) -> bool {
    g.item_event(FormId::PLAYER_REF, item, fnv_game::game::event::ON_ADD, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0)))
}

/// The player dropped `item` into the world: its OnDrop block [the same].
pub fn dropped(g: &mut Game, item: FormId) -> bool {
    g.item_event(FormId::PLAYER_REF, item, fnv_game::game::event::ON_DROP, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0)))
}

/// `count` of `item` go from `from` to `to`; what the player wore of them comes off first
/// (its OnUnequip, its effects) [NVForever nvf-play script.rs `observe_inventory`].
pub fn hand_over(g: &mut Game, from: FormId, to: FormId, item: FormId, count: i32, at: fnv_sim::inventory::Pick) -> i32 {
    let me = FormId::PLAYER_REF;
    let off = from == me && g.world.inventory_mut(me).is_ok_and(|i| i.take_would_unequip(item, count, at));
    let moved = g.world.transfer_at(from, to, item, count, at).unwrap_or(0);
    if off && moved > 0 {
        g.item_event(me, item, fnv_game::game::event::ON_UNEQUIP, Some(fnv_script::vm::Value::Ref(me.0)));
        g.sync_actor_effects(me);
    }
    moved
}

/// Moves `count` of the units of `item` that `at` names from `from` to `to`; they keep their condition, mods and owner.
pub fn loot_move_at(g: &mut Game, from: FormId, to: FormId, item: FormId, count: i32, at: fnv_sim::inventory::Pick) -> i32 {
    let moved = hand_over(g, from, to, item, count, at);
    if moved <= 0 {
        return 0;
    }
    // Corpse inventories do not inherit the cell's ownership. Pickpocketing has its own hook.
    if to == FormId::PLAYER_REF && !g.world.placed.get(from).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE")) {
        g.player_stole(None, Some(from), item, moved);
    }
    if to == FormId::PLAYER_REF {
        gained(g, item);
    }
    moved
}

pub fn lock_opened(g: &mut Game, reference: FormId, level: fnv_game::lockpick::Level, picked: bool) {
    if !g.world.lock_of(reference).is_some_and(|lock| lock.locked) {
        return;
    }
    fnv_game::lockpick::opened(g, reference, level, picked);
    if g.world.lock_of(reference).is_some_and(|lock| !lock.locked) {
        g.player_opened_lock(reference);
    }
}

/// The levels of fame and infamy of the player's real reputation `rep`.
fn standing(g: &Game, rep: FormId) -> (usize, usize) {
    let scale = g.data.reputations.get(&rep).copied().unwrap_or(0.0) as f64;
    let [infamy, fame] = fnv_game::functions::reputation_real(g, rep);
    (fnv_game::functions::reputation_level(fame, scale), fnv_game::functions::reputation_level(infamy, scale))
}

/// The box shown when a reputation's title changes, when `front` is one's: its name, the
/// title and its description, fame against infamy [observed: NVForever
/// engine/nvf-play/src/reputation.rs `panel`].
pub fn reputation_box(g: &Game, front: FormId) -> Option<(String, String, std::cmp::Ordering)> {
    let name = g.data.reputation_names.get(&front)?.clone();
    let (fame, infamy) = standing(g, front);
    let (title, text) = crate::gamegeneral::reputation_title(g, fame, infamy);
    Some((name, format!("{title}\n{text}"), fame.cmp(&infamy)))
}

/// The titles last shown, by reputation (none before the first look at the game).
#[derive(Default)]
pub struct Standings(Option<BTreeMap<FormId, (usize, usize)>>);

impl crate::gamelayer::GameLayer {
    /// Whether the player's perks have an entry at `point`.
    pub fn player_has_entry(&mut self, point: u8) -> bool {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => g.player_has_entry(point),
            _ => false,
        }
    }

    /// Opens the box of each reputation whose title changed since it was last shown, once
    /// `settled` (the last fight over for a while) [NVForever reputation.rs `watch`]:
    /// whether the last one rose in fame, for the sound.
    pub fn standings_changed(&mut self, shown: &mut Standings, settled: bool) -> Option<bool> {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else {
            shown.0 = None;
            return None;
        };
        if shown.0.is_some() && !settled {
            return None;
        }
        let now: BTreeMap<FormId, (usize, usize)> = g.player.reputation.keys().chain(g.player.reputation_hidden.keys()).filter(|r| g.data.reputation_names.contains_key(r)).map(|&r| (r, standing(g, r))).collect();
        let Some(before) = shown.0.replace(now.clone()) else { return None };
        let mut good = None;
        for (rep, at) in now {
            let was = before.get(&rep).copied().unwrap_or((0, 0));
            if was == at {
                continue;
            }
            crate::info!("Reputation: {} is now {} (fame level {}, infamy level {})", g.data.name(rep), crate::gamegeneral::reputation_title(g, at.0, at.1).0, at.0, at.1);
            g.show_box(rep);
            good = Some(at.0 > was.0);
        }
        good
    }
}

#[derive(Default)]
pub struct Reputation(BTreeMap<FormId, [f64; 2]>);

impl Reputation {
    pub fn new(g: &Game) -> Self {
        Self(g.data.reputation_names.keys().map(|&id| (id, fnv_game::functions::reputation_real(g, id))).collect())
    }

    pub fn changes(&mut self, g: &Game, mut changed: impl FnMut(FormId, &'static str, f64)) {
        for (&id, before) in &mut self.0 {
            let now = fnv_game::functions::reputation_real(g, id);
            for (axis, name) in ["infamy", "fame"].into_iter().enumerate() {
                let delta = now[axis] - before[axis];
                if delta.abs() > 1e-9 {
                    changed(id, name, delta);
                }
            }
            *before = now;
        }
    }
}

#[cfg(test)]
#[path = "tests/gamecrime.rs"]
mod tests;
