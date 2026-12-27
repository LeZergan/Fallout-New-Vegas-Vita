//! What the HUD reads from NVForever's game: the active quest's targets for the compass
//! (each where it is, or the door towards it in another place) and the sneak word (from the
//! actors' detection and awareness of the player) [NVForever docs/spec-notes/hud.md §9, §11].

use crate::gamelayer::GameLayer;
use fnv_game::quest_targets::{DoorGraph, Place as QuestPlace};
use fnv_sim::FormId;

impl GameLayer {
    /// The quest the game made active since `seen` (ForceActiveQuest, a completed quest's
    /// Next Quest), by name [NVForever pipboy/data.rs, `UiRequests::active_quest`].
    pub fn forced_quest(&self, seen: &mut u64) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        if std::mem::replace(seen, g.ui.active_quest_count) == g.ui.active_quest_count {
            return None;
        }
        g.data.quests.get(&g.ui.active_quest?)?.name.clone().filter(|n| !n.trim().is_empty())
    }

    /// God mode, set when `to` says so (test travel).
    pub fn god_mode(&mut self, to: Option<bool>) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        if let Some(on) = to {
            g.toggles.god_mode = on;
        }
        g.toggles.god_mode
    }

    /// Health back, stimpaks, caps and rounds `ammo` (test travel).
    pub fn test_supplies(&mut self, ammo: Option<u32>) {
        let GameLayer::Running(g, ..) = self else { return };
        let ctx = || fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
        let mut lines = vec!["player.RestoreAV Health 9999".to_string(), "player.AddItem Stimpak 10".into(), "player.AddItem Caps001 1000".into()];
        let name = ammo.and_then(|a| Some((g.data.name(FormId(a)), a)));
        lines.extend(name.map(|(n, _)| format!("player.AddItem {n} 200")));
        for l in lines {
            if let Err(e) = g.run_source(&l, ctx()) {
                crate::warn!("Test travel: {l}: {e}");
            }
        }
    }

    /// Where quest `name`'s first marked target is: whether in a room, the room or worldspace,
    /// and the place there (test travel).
    pub fn quest_goal(&mut self, name: &str) -> Option<(bool, u32, [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        let quest = g.quests.iter().filter(|(_, st)| st.running && !st.completed).map(|(id, _)| *id).find(|id| g.data.quests.get(id).and_then(|q| q.name.as_deref()) == Some(name))?;
        let refs = g.world.placed;
        g.check_quest_targets(quest).into_iter().filter(|c| c.shown).find_map(|c| {
            let (cell, pos) = match g.world.peek(c.target) {
                Some(s) if s.cell.is_some() => (s.cell?, s.pos),
                _ => refs.get(c.target).and_then(|p| Some((p.cell?, p.pos)))?,
            };
            Some(match QuestPlace::of_cell(refs, cell) {
                QuestPlace::Interior(c) => (true, c.0, pos),
                QuestPlace::World(w) => (false, w.0, pos),
            })
        })
    }

    /// The quest to follow in a save that names none (made before the game chose one by
    /// itself): the first running with an objective to do, by name.
    pub fn first_quest(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.quests.iter()
            .filter(|(_, st)| st.running && !st.completed && st.objectives.values().any(|o| o.displayed && !o.completed))
            .filter_map(|(id, _)| g.data.quests.get(id)?.name.clone()).filter(|n| !n.trim().is_empty()).min()
    }

    /// Whether the rules know an active quest (none in a game just loaded: [`Self::picked_quest`]).
    pub fn knows_active_quest(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.ui.active_quest.is_some())
    }

    /// The player's own pick on the Pip-Boy, for the scripts that ask (GetActiveQuest).
    pub fn picked_quest(&mut self, name: &str) {
        let GameLayer::Running(g, ..) = self else { return };
        let id = g.quests.iter().filter(|(_, st)| st.running && !st.completed).map(|(id, _)| *id).find(|id| g.data.quests.get(id).and_then(|q| q.name.as_deref()) == Some(name));
        if id.is_some() {
            g.ui.active_quest = id;
        }
    }

    /// The player's own map marker as the game holds it: its worldspace and place there.
    pub fn custom_marker(&self) -> Option<(u32, glam::Vec3)> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.custom_map_marker().map(|(w, p)| (w.0, glam::Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)))
    }

    pub fn set_custom_marker(&mut self, at: Option<(u32, glam::Vec3)>) {
        let GameLayer::Running(g, ..) = self else { return };
        g.other.jg8.custom_marker = at.map(|(w, p)| (FormId(w), [f64::from(p.x), f64::from(p.y), f64::from(p.z)]));
    }

    /// The active quest's marked targets, as world positions in the player's place
    /// (`interior`, else the Mojave): a target here where it is, one elsewhere at the first
    /// door of the shortest way to it. The active quest is the Pip-Boy's (the first running
    /// one with an objective shown, by name); `doors` keeps the door graph between calls.
    pub fn quest_marks(&mut self, interior: Option<u32>, world: u32, active: Option<&str>, feet: [f32; 3], doors: &mut Option<DoorGraph>) -> Vec<[f32; 3]> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let mut running: Vec<(String, FormId)> = g
            .quests
            .iter()
            .filter(|(_, st)| st.running && !st.completed && st.objectives.values().any(|o| o.displayed))
            .filter_map(|(id, _)| Some((g.data.quests.get(id)?.name.clone()?, *id)))
            .filter(|(n, _)| !n.trim().is_empty())
            .collect();
        running.sort();
        // The active one; none is active after one completes, until another shows an
        // objective or the player picks one (as the original).
        let Some(&(_, quest)) = active.and_then(|a| running.iter().find(|(n, _)| n == a)) else { return Vec::new() };
        let checks = g.check_quest_targets(quest);
        let here = match interior {
            Some(c) => QuestPlace::Interior(FormId(c)),
            None => QuestPlace::World(FormId(world)),
        };
        let refs = g.world.placed;
        let graph = doors.get_or_insert_with(|| DoorGraph::build(refs));
        let mut out = Vec::new();
        for c in checks.iter().filter(|c| c.shown) {
            let at = match g.world.peek(c.target) {
                Some(s) if s.cell.is_some() => s.cell.map(|cell| (cell, s.pos)),
                _ => refs.get(c.target).and_then(|p| Some((p.cell?, p.pos))),
            };
            let Some((cell, pos)) = at else { continue };
            let there = QuestPlace::of_cell(refs, cell);
            if there == here {
                out.push(pos);
                continue;
            }
            if let Some(door) = graph.first_door(&g.world, here, there, c.ignores_locks).map(|d| graph.nearest_beside(&g.world, here, d, feet, c.ignores_locks)) {
                if let Some(p) = g.world.peek(door).map(|s| s.pos).or_else(|| refs.get(door).map(|d| d.pos)) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// The sneak word: Danger when an actor fights the player, Caution when one is alert to
    /// (or searching for) the player, Detected when one has the player in its detected band,
    /// else Hidden; companions count for none [NVForever hud.md §9].
    pub fn sneak_word(&self) -> nvv_game::hud::SneakWord {
        use fnv_game::awareness::State;
        use nvv_game::hud::SneakWord;
        let GameLayer::Running(g, ..) = self else { return SneakWord::Hidden };
        let me = FormId::PLAYER_REF;
        let companion = |d: FormId| g.is_teammate(d) || g.with_player(d);
        let mut word = SneakWord::Hidden;
        for (&who, w) in &g.awareness.actors {
            if !w.targets.contains_key(&me) || companion(who) {
                continue;
            }
            match w.state {
                State::Combat => return SneakWord::Danger,
                State::Alert | State::Lost => word = SneakWord::Caution,
                _ => {}
            }
        }
        if word == SneakWord::Hidden && !g.detection.detected_by(me, |d| !companion(d)).is_empty() {
            word = SneakWord::Detected;
        }
        word
    }

    /// Whether world reference `r` is owned by someone other than the player (taking/opening
    /// it would be a crime).
    pub fn is_owned_by_other(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.owned_by_other(FormId(r)).is_some()
    }

    /// Locked level (`0..=100`, or `255` Requires Key) when `r` has an active lock.
    pub fn lock_prompt(&self, r: u32) -> Option<u8> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.lock_of(FormId(r)).filter(|l| l.locked).map(|l| l.level)
    }

    /// The line under the name of the locked `r`: its lock's level, or that the player has
    /// its key ("[Lock Level - Easy]", "[Requires Key]"); of an unlocked container or a body
    /// (`holds`) with nothing in it: "[EMPTY]"; of a terminal not hacked yet, how hard it is (HUDMainMenu::SetInfoForRef @fnv 0x00775a00,
    /// fallout/interface/menus/hudmainmenu.cpp).
    pub fn prompt_note(&mut self, r: u32, holds: bool) -> Option<String> {
        use crate::gamewords::word;
        let GameLayer::Running(g, ..) = self else { return None };
        if let Some(l) = g.world.lock_of(FormId(r)).filter(|l| l.locked) {
            let key = l.key.is_some_and(|k| g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).is_some_and(|i| i.count(k) > 0));
            let level = lock_level_word(l.level);
            return Some(if key {
                format!("[{} - {}]", word(g, "sLockLevelText", "Lock Level"), word(g, "sOpenWithKey", "Open with key"))
            } else if level.0 == "sLockLevelNameImpossible" {
                format!("[{}]", word(g, level.0, level.1))
            } else {
                format!("[{} - {}]", word(g, "sLockLevelText", "Lock Level"), word(g, level.0, level.1))
            });
        }
        if let Some(base) = g.world.get(FormId(r)).ok().map(|s| s.base).filter(|_| !holds) {
            let hard = fnv_game::terminal::still_locked(g, FormId(r), base)?;
            const LEVELS: [u8; 6] = [0, 25, 50, 75, 100, 255];
            let level = lock_level_word(LEVELS[hard.code().min(5) as usize]);
            let own = word(g, level.0, level.1);
            return Some(if hard.code() >= 5 { format!("[{own}]") } else { format!("[{} - {own}]", word(g, "sLockLevelText", "Lock Level")) });
        }
        if !holds {
            return None;
        }
        let forms = g.world.forms;
        let inv = g.world.inventory_mut(FormId(r)).ok()?;
        let some = inv.groups().into_iter().any(|(id, extra, n)| n > 0 && !extra.live && forms.item(id).is_some_and(|i| !i.non_playable));
        let beside = || !g.world.dropped_beside(FormId(r)).is_empty();
        (!some && !beside()).then(|| word(g, "sEmpty", "[EMPTY]"))
    }

    /// How many units the item lying at `r` is, and in what condition.
    pub fn lying(&self, r: u32) -> (i32, Option<crate::gamebarter::Lot>) {
        let GameLayer::Running(g, ..) = self else { return (1, None) };
        if let Some(s) = g.world.peek(FormId(r)) {
            return (s.count, Some(crate::gamebarter::lot_of(&s.extra)));
        }
        let Some(p) = g.world.placed.get(FormId(r)) else { return (1, None) };
        let extra = fnv_sim::inventory::Extra { condition: p.health, ..Default::default() };
        (g.world.forms.placed_count(p.base, p.count), Some(crate::gamebarter::lot_of(&extra)))
    }
}

/// A lock level's setting and English word.
fn lock_level_word(level: u8) -> (&'static str, &'static str) {
    use fnv_game::lockpick::Level;
    if level >= 255 {
        return ("sLockLevelNameImpossible", "Requires Key");
    }
    match Level::of(level) {
        Level::VeryEasy => ("sLockLevelNameVeryEasy", "Very Easy"),
        Level::Easy => ("sLockLevelNameEasy", "Easy"),
        Level::Average => ("sLockLevelNameAverage", "Average"),
        Level::Hard => ("sLockLevelNameHard", "Hard"),
        Level::VeryHard => ("sLockLevelNameVeryHard", "Very Hard"),
        Level::RequiresKey => ("sLockLevelNameImpossible", "Requires Key"),
    }
}

/// HUDMainMenu::SetMenuMode (@fnv 0x00771700, decomp interface/menus/hudmainmenu.cpp):
/// with the player's movement turned off (DisablePlayerControls, control flag 1) and no
/// lock being picked, the HUD takes mode 12 (HMM_MOVEMENT_DISABLED) and shows only the
/// pieces of flags 0x1514. Those leave out 0x1 and 0x8 (the left and right corners: in
/// the sniper scope's mode only 0x8 stays, the corner with the ammunition) and 0x40 (the
/// crosshair, the bit the iron sights take away). The opening keeps the player still in
/// Doc Mitchell's house with no HUD until the Vit-o-Matic.
pub const MOVEMENT_DISABLED_FLAGS: u32 = 0x1514;

/// HUD flags of the original's run-and-gun mode (mode 2): every piece.
pub const RUN_AND_GUN_FLAGS: u32 = 0x1ffff;

/// The HUD's flags for this frame from the movement control (see
/// [`MOVEMENT_DISABLED_FLAGS`]).
pub fn hud_flags(movement_off: bool) -> u32 {
    if movement_off { MOVEMENT_DISABLED_FLAGS } else { RUN_AND_GUN_FLAGS }
}

/// Whether the corners (health, compass; action points, weapon) show under `flags`.
pub fn corners_shown(flags: u32) -> bool {
    flags & 0x1 != 0 && flags & 0x8 != 0
}

/// Whether the crosshair shows under `flags`.
pub fn crosshair_shown(flags: u32) -> bool {
    flags & 0x40 != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hud_corners_and_crosshair_go_while_movement_is_off() {
        assert!(corners_shown(hud_flags(false)) && crosshair_shown(hud_flags(false)));
        assert!(!corners_shown(hud_flags(true)) && !crosshair_shown(hud_flags(true)));
        // The subtitles' and messages' pieces stay (0x100, 0x1000).
        assert_eq!(hud_flags(true) & 0x1100, 0x1100);
    }
}
