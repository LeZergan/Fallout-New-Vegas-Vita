// SPDX-License-Identifier: GPL-3.0-or-later
use fnv_sim::FormId;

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
    /// Where the camera is and looks (a unit vector).
    pub eyes: [f32; 3],
    pub ahead: [f32; 3],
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

/// Keep only scan positions, never hostility, sight results or target IDs.
/// Using the same round for observer and opponent rotation permanently
/// skipped pairs when the two list lengths shared a factor.
#[derive(Default)]
pub struct FightScan {
    round: u64,
    visits: Vec<Visit>,
}

struct Visit {
    id: u32,
    last: u64,
    next: usize,
}

const MAX_PEOPLE: usize = 24;
const PAIR_BUDGET: usize = 2;

impl FightScan {
    pub fn begin(&mut self, nearby: &[Seen]) {
        self.round = self.round.saturating_add(1);
        let people = &nearby[..nearby.len().min(MAX_PEOPLE)];
        self.visits.retain(|v| people.iter().any(|p| p.id == v.id));
        // Record arrival even for an observer we cannot serve yet. Otherwise
        // repeated reshuffling can keep it "new" indefinitely.
        for person in people {
            if !self.visits.iter().any(|v| v.id == person.id) {
                self.visits.push(Visit { id: person.id, last: self.round - 1, next: 0 });
            }
        }
    }

    /// Older observers go first even if the player sight cache reorders
    /// the slice. New arrivals start alongside those seen last round.
    fn order(&self, observers: &[Seen]) -> impl Iterator<Item = usize> {
        let n = observers.len().min(MAX_PEOPLE);
        let mut order = [(0u64, 0usize, 0usize); MAX_PEOPLE];
        for (rank, i) in nvv_game::combat::observer_order(n, self.round as usize).enumerate() {
            let last = self.visits.iter().find(|v| v.id == observers[i].id)
                .map_or(self.round.saturating_sub(1), |v| v.last);
            order[rank] = (last, rank, i);
        }
        order[..n].sort_unstable();
        order.into_iter().take(n).map(|(_, _, i)| i)
    }

    fn advance(&mut self, id: u32) -> usize {
        if let Some(v) = self.visits.iter_mut().find(|v| v.id == id) {
            v.last = self.round;
            let turn = v.next;
            v.next = turn.wrapping_add(1);
            return turn;
        }
        0
    }
}

// fallout/ai/actor.cpp Actor::GetCombatTarget @fnv 0x008a0360 and
// GetShouldAttackActor @fnv 0x008b06d0 distinguish a current target from
// actors fighting us. Scheduling their sight checks is specific to Vita.
// Keep the current target first. Otherwise share the first check among
// equally urgent threats, even when the nearest never clears cover.
fn order_threats(candidates: &mut [(u8, f32, &Seen)], turn: usize) {
    // Start with the nearest. On later visits use stable IDs within
    // each group so crossing paths cannot cancel the rotation. opponent()
    // rotates idle candidates itself, so only rotate urgent groups here.
    candidates.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| {
                if turn > 0 && a.0 != 0 {
                    a.2.id.cmp(&b.2.id)
                } else {
                    a.1.total_cmp(&b.1).then(a.2.id.cmp(&b.2.id))
                }
            })
    });
    let Some(&(priority @ (1 | 2), _, _)) = candidates.first() else { return };
    let count = candidates.partition_point(|p| p.0 == priority);
    if count > 1 {
        candidates[..count].rotate_left(turn % count);
    }
}

/// CombatController::IsTargetUndetectable (fallout/ai/combatcontroller.cpp,
/// @fnv 0x009818b0) depends on the target. Reuse NVForever's pair detection
/// and faction rules for nearby combatants. Never substitute player LOS.
pub fn sense_fighters(
    g: &mut fnv_game::Game<'_>,
    me: &PlayerSense,
    observers: &[Seen],
    nearby: &[Seen],
    scan: &mut FightScan,
    mut clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
    light: impl Fn([f32; 3]) -> f64,
) {
    use fnv_game::detection::{Settings, Situation};
    let mut settings = None;
    let mut budget = PAIR_BUDGET;
    // fallout/ai/actor.cpp Actor::GetShouldAttackActor @fnv 0x008b06d0.
    // Test actual relations before spending sight rays. Requiring combat
    // here deadlocked encounters where neither side had started a fight.
    let mut candidates = Vec::with_capacity(nearby.len().min(MAX_PEOPLE));
    for n in scan.order(observers) {
        let watcher = &observers[n];
        let id = FormId(watcher.id);
        if g.is_dead(id) || g.ai_off(id) || g.asleep(id) {
            continue;
        }
        let current = g.combat_target_of(id);
        // One fighting the player looks at the others too: CombatGroup::GetBestTarget
        // @fnv 0x00986c60 (fallout/ai/combat/combatgroup.cpp) weighs every target the
        // group knows, so a companion beside it draws it off the player.
        candidates.clear();
        for other in nearby.iter().take(MAX_PEOPLE) {
            let target = FormId(other.id);
            if target == id {
                continue;
            }
            let d = (0..3)
                .map(|i| (watcher.eyes[i] - other.eyes[i]).powi(2))
                .sum::<f32>();
            if d >= 3000.0 * 3000.0 {
                continue;
            }
            let priority = if current == Some(target) {
                0
            } else if g.combat_target_of(target) == Some(id) {
                1
            } else if g.awareness.get(target).is_some_and(|a| a.state.in_combat()) {
                2
            } else {
                3
            };
            candidates.push((priority, d, other));
        }
        let turn = scan.advance(watcher.id);
        order_threats(&mut candidates, turn);
        if let Some(&(priority, d, other)) = nvv_game::combat::opponent(
            &candidates,
            turn,
            |p| p.0 < 3,
            |p| {
                let target = FormId(p.2.id);
                !g.is_dead(target)
                    && (g.would_attack(id, target)
                        || (p.0 == 1
                            && !g.is_ghost(target)
                            && !g.comrades(id, target)
                            && !g.combat_disabled(id)))
            },
        ) {
            let target = FormId(other.id);
            let motion = g.motion(target);
            let visible = fnv_game::sight::in_view(watcher.eyes, watcher.facing, other.eyes);
            let sit = Situation {
                distance: d.sqrt() as f64,
                exterior: me.exterior,
                line_of_sight: visible && clear(watcher.eyes, other.eyes),
                in_view: visible,
                // The light where the target stands, not the player's (no Pip-Boy).
                light: light(other.feet),
                moving: motion.moving,
                running: motion.running,
                sneaking: motion.sneaking,
                action_sound: 0.0,
                sound_cover: 0.0,
                detector_alert: current.is_some(),
                detector_asleep: false,
                in_combat_with_someone_else: current.is_some_and(|t| t != target),
                camera_sight: None,
            };
            let settings = settings.get_or_insert_with(|| Settings::read(g));
            let (det, _) = g.detect(settings, id, target, &sit);
            // Actor::GetShouldAttackActor @fnv 0x008b06d0 treats an actor
            // already fighting us as an attacker, before its first hit.
            // Use the NPC grudge path only after detection. Do not generate
            // damage, player crime, or the GetAttacked hit flag.
            if priority == 1
                && det.band == fnv_game::detection::Band::Detected
                && !g.would_attack(id, target)
            {
                g.end_detection_hostility();
                g.attacked_by_actor(id, target);
            }
            g.observe_threat(id, target, &det, other.feet);
            budget -= 1;
            if budget == 0 {
                break;
            }
        }
    }
}

/// Whether `at` is in the camera's picture (about its half-diagonal, 45 degrees).
fn in_camera(eyes: [f32; 3], ahead: [f32; 3], at: [f32; 3]) -> bool {
    let to = [at[0] - eyes[0], at[1] - eyes[1], at[2] - eyes[2]];
    let len = to.iter().map(|v| v * v).sum::<f32>().sqrt();
    to.iter().zip(ahead).map(|(a, b)| a * b).sum::<f32>() >= len * 0.7
}

/// The player's eye height above the feet (game units), for its chest in detection.
pub const PLAYER_EYE: f32 = 118.0;

/// The first half of a detection round: each of `people` measures the player
/// (`Game::detect`, NVForever's detection with light, movement, sneaking, sight and the
/// shot's sound) and weighs it as a threat; their bands (0 hidden, 1 noticed, 2 detected)
/// go to `bands`, changes to `log`. `probe(k)` marks where the time went
/// (`gamecombat::DETECT_PARTS`).
pub fn measure_player(g: &mut fnv_game::Game<'_>, me: &PlayerSense, people: &[Seen], bands: &mut Vec<(u32, u8)>, log: &mut Vec<String>, probe: &mut dyn FnMut(usize)) {
    use fnv_game::detection::{Band, Settings, Situation};
    let player = FormId::PLAYER_REF;
    // How the player moves, for IsSneaking, IsMoving and the round.
    g.set_motion(player, fnv_game::functions::senses::Motion {
        moving: me.moving, running: me.running, sneaking: me.sneaking, run_mode: !me.sneaking,
        swimming: me.swimming, in_air: me.in_air, ..Default::default()
    });
    let settings = Settings::read(g);
    g.detection.measures_player = true;
    g.begin_detection_round();
    let chest = [me.feet[0], me.feet[1], me.feet[2] + PLAYER_EYE * 0.75];
    probe(0);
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
        probe(0);
        let (det, before) = g.detect(&settings, id, player, &sit);
        probe(1);
        g.observe_threat(id, player, &det, me.feet);
        probe(2);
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
        // The player measures them too, by the camera: player.GetLineOfSight and
        // GetDetected in the scripts [NVForever engine detection.rs].
        let motion = g.motion(id);
        let seen = Situation {
            distance: d as f64,
            exterior: me.exterior,
            line_of_sight: clear,
            in_view: clear,
            light: me.light,
            moving: motion.moving,
            running: motion.running,
            sneaking: motion.sneaking,
            camera_sight: Some(clear && in_camera(me.eyes, me.ahead, p.eyes)),
            ..Default::default()
        };
        g.detect(&settings, player, id, &seen);
        probe(1);
    }
    // The NPC pairs immediately following use the same faction cache.
    probe(0);
}

/// Most lines of sight cast for noises in a round.
const HEAR_RAYS: usize = 6;

/// How the people near move: what IsMoving, IsRunning and IsSneaking answer for them and
/// what others make of them (NVForever's engine tells it each round, detection.rs); those
/// not near are forgotten. `people`: who, moving, running.
pub fn tell_motions(g: &mut fnv_game::Game<'_>, people: &[(u32, bool, bool)]) {
    g.senses.motion.retain(|k, _| *k == FormId::PLAYER_REF || people.iter().any(|p| p.0 == k.0));
    for &(id, moving, running) in people {
        let id = FormId(id);
        let sneaking = g.sneaks(id);
        g.set_motion(id, fnv_game::functions::senses::Motion { moving, running, sneaking, run_mode: running, ..Default::default() });
    }
}

/// Who of `people` hears the noises: shots striking, shots in flight, explosions, and those
/// scripts made (CreateDetectionEvent). One that would attack who made it and is not
/// fighting goes to look (`Game::hear_event`; NVForever engine detection.rs).
pub fn hear(g: &mut fnv_game::Game<'_>, me: &PlayerSense, people: &[Seen], noises: Vec<fnv_game::awareness::DetectionEvent>, reach: f32, mut clear: impl FnMut([f32; 3], [f32; 3]) -> bool, log: &mut Vec<String>) {
    use fnv_game::detection::{Settings, Situation};
    for n in noises {
        g.queue_detection_event(n);
    }
    let events = g.take_detection_events();
    if events.is_empty() {
        return;
    }
    let settings = Settings::read(g);
    let player = FormId::PLAYER_REF;
    let mut rays = HEAR_RAYS;
    g.begin_detection_round();
    for ev in events {
        if ev.owner == player && g.toggles.detection_off {
            continue;
        }
        for p in people {
            let id = FormId(p.id);
            let d = (0..3).map(|k| (p.feet[k] - ev.at[k]).powi(2)).sum::<f32>().sqrt();
            if id == ev.owner || d > reach || g.is_dead(id) || g.ai_off(id) || g.awareness.state(id) == fnv_game::awareness::State::Combat || !g.would_attack(id, ev.owner) {
                continue;
            }
            let sight = rays > 0 && {
                rays -= 1;
                clear(p.eyes, ev.at)
            };
            // Heard, not seen.
            let sit = Situation {
                distance: d as f64,
                exterior: me.exterior,
                line_of_sight: sight,
                in_view: false,
                sneaking: ev.owner == player && me.sneaking,
                action_sound: ev.level,
                detector_alert: g.awareness.state(id).in_combat(),
                detector_asleep: g.asleep(id),
                ..Default::default()
            };
            let pair = g.detection_pair(id, ev.owner);
            let det = settings.evaluate(&pair, &sit);
            if g.hear_event(id, &ev, &det) {
                log.push(format!("Detection: {} hears {:?} {d:.0} away ({:.0})", g.data.name(id), ev.kind, det.value));
            }
        }
    }
    g.end_detection_round();
}

/// The end of a detection round: who was not measured is lost, crimes and hostility are
/// settled, hits (victim, attacker, where) make their victims turn and fight, allies take up
/// fights and comrades are alarmed. Back: who of `people` now fights the player, or runs from
/// anyone: the actor, its enemy, and whether it flees (`hitrules::flees_now`). `probe(k)` as [`measure_player`].
///
/// [`settle_some`] to its end.
pub fn settle_round(
    cd: Option<&crate::hitrules::CombatData>,
    g: &mut fnv_game::Game<'static>,
    people: &[Seen],
    hits: &[(u32, u32, [f32; 3])],
    checks: &mut crate::hitrules::FleeChecks,
    log: &mut Vec<String>,
    probe: &mut dyn FnMut(usize),
) -> Vec<(u32, u32, bool)> {
    let (mut at, mut out) = (Settling::default(), Vec::new());
    settle_some(cd, g, people, hits, checks, log, probe, &mut at, &mut out, &|| false);
    out
}

/// How far a round's end has come ([`settle_some`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settling {
    stage: u8,
    allies: usize,
    /// How many of the people have been asked whom they fight.
    asked: usize,
}

impl Settling {
    pub fn begun(&self) -> bool {
        *self != Self::default()
    }
}

/// The end of a detection round ([`settle_round`]) from where it stands (`at`) until it is done
/// (true) or `enough` says to stop between two of its steps: twenty people in a fight took 15 to
/// 25 ms of one frame, every 0.4 s (the Vita, 2026-12-25). `out` grows with what it finds.
#[allow(clippy::too_many_arguments)]
pub fn settle_some(
    cd: Option<&crate::hitrules::CombatData>,
    g: &mut fnv_game::Game<'static>,
    people: &[Seen],
    hits: &[(u32, u32, [f32; 3])],
    checks: &mut crate::hitrules::FleeChecks,
    log: &mut Vec<String>,
    probe: &mut dyn FnMut(usize),
    at: &mut Settling,
    out: &mut Vec<(u32, u32, bool)>,
    enough: &dyn Fn() -> bool,
) -> bool {
    g.begin_detection_round();
    if at.stage > 0 {
        g.end_detection_hostility();
    }
    loop {
        match at.stage {
            0 => settle_hits(g, people, hits, log, probe),
            1 => {
                at.allies = g.call_allies();
                probe(6);
            }
            2 => {
                g.settle_awareness();
                probe(7);
            }
            3 => settle_alarms(g, people, at.allies, log, probe),
            _ => {
                if at.asked == 0 {
                    // A confidence modifier belongs to this fight only. CombatState_CheckShouldFlee
                    // (decomp src/staging/blk_009a0000_od.cpp @fnv 0x009a1380) requires
                    // a target and compares the actor's own modified confidence.
                    checks.retain(|&r, _| g.combat_target_of(FormId(r)).is_some());
                }
                while let Some(p) = people.get(at.asked) {
                    at.asked += 1;
                    out.extend(whom_it_fights(cd, g, p.id, checks, log));
                    if at.asked < people.len() && enough() {
                        probe(9);
                        g.end_detection_round();
                        return false;
                    }
                }
                probe(9);
                g.end_detection_round();
                return true;
            }
        }
        at.stage += 1;
        if enough() {
            g.end_detection_round();
            return false;
        }
    }
}

/// Who was not measured is lost, crimes are settled, and the hits make their victims turn.
fn settle_hits(g: &mut fnv_game::Game<'static>, people: &[Seen], hits: &[(u32, u32, [f32; 3])], log: &mut Vec<String>, probe: &mut dyn FnMut(usize)) {
    let player = FormId::PLAYER_REF;
    g.detection.measures_player = true;
    g.detection.forget_older_than(g.time - 1.0);
    let drawn: std::collections::BTreeSet<FormId> = people.iter().map(|p| FormId(p.id)).chain([player]).collect();
    g.lose_unmeasured(&drawn);
    probe(3);
    g.crime_tick();
    // Who warns and then attacks one who comes inside its aggro radius, on the same clock
    // (NVForever nvf-play crime.rs `tick`).
    let turned = g.aggro_tick();
    if turned > 0 {
        log.push(format!("Aggro: {turned} attack the player who came too near"));
    }
    g.end_detection_hostility();
    probe(4);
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
    probe(5);
}

/// The comrades of those who began to fight are alarmed.
fn settle_alarms(g: &mut fnv_game::Game<'static>, people: &[Seen], allies: usize, log: &mut Vec<String>, probe: &mut dyn FnMut(usize)) {
    let player = FormId::PLAYER_REF;
    let map: std::collections::BTreeMap<FormId, [f32; 3]> = people.iter().map(|p| (FormId(p.id), p.feet)).collect();
    let alarmed = g.raise_alarms(&map);
    probe(8);
    for c in g.awareness.take_changes() {
        if c.about == Some(player) || c.to == fnv_game::awareness::State::Combat {
            log.push(format!("Awareness: {} {} -> {}{}", g.data.name(c.actor), c.from.name(), c.to.name(), c.about.map(|a| format!(" about {}", g.data.name(a))).unwrap_or_default()));
        }
    }
    if allies > 0 || alarmed > 0 {
        log.push(format!("Detection: {allies} allies take up the fight, {alarmed} comrades alarmed"));
    }
}

/// Whom `r` fights or runs from now, and whether it runs.
fn whom_it_fights(cd: Option<&crate::hitrules::CombatData>, g: &mut fnv_game::Game<'static>, r: u32, checks: &mut crate::hitrules::FleeChecks, log: &mut Vec<String>) -> Option<(u32, u32, bool)> {
    let id = FormId(r);
    if g.is_dead(id) || g.ai_off(id) {
        return None;
    }
    // Its own pick: being on a target list does not mean it fights that one. Whoever it
    // is, the same check decides (@fnv 0x009a1380 asks only that there is a target).
    let foe = g.combat_target_of(id)?;
    let foe_at = g.world.peek(foe).map(|s| s.pos);
    // Respect the rules engine's active flight, including ForceFlee.
    // A stale renderer flag cannot turn a new encounter into a rout.
    let flees = if let Some(f) = g.awareness.tactics.flights.get(&id) {
        if f.from != foe {
            return None;
        }
        foe_at.is_none_or(|at| crate::hitrules::still_flees(g, id, foe, at, checks, log))
    } else if crate::hitrules::flees_now(cd, g, id, foe, checks, log) {
        g.start_flight(id, foe, foe_at?);
        true
    } else {
        false
    };
    (flees || foe == FormId::PLAYER_REF).then_some((r, foe.0, flees))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(id: u32) -> Seen {
        Seen { id, feet: [0.; 3], eyes: [0.; 3], facing: [0., 1.], clear: true }
    }

    #[test]
    fn blocked_nearest_attacker_cannot_monopolize_sight() {
        let people = [actor(1), actor(2), actor(3)];
        for priority in [1, 2] {
            let mut rays = Vec::new();
            for turn in 0..4 {
                let mut candidates = [
                    (priority, 10., &people[0]),
                    (priority, if turn % 2 == 0 { 20. } else { 5. }, &people[1]),
                    (3, 1., &people[2]),
                ];
                order_threats(&mut candidates, turn);
                let pick = nvv_game::combat::opponent(&candidates, turn, |p| p.0 < 3, |_| true).unwrap();
                rays.push(pick.2.id);
            }
            assert_eq!(rays, [1, 2, 1, 2]);
        }
        let mut locked = [(0, 40., &people[2]), (1, 10., &people[0]), (1, 20., &people[1])];
        order_threats(&mut locked, 1);
        assert_eq!(locked[0].2.id, 3);
    }

    #[test]
    fn crossing_idle_opponents_cannot_keep_the_clear_target_out_of_sight() {
        let people = [actor(1), actor(2)];
        let mut rays = Vec::new();
        for turn in 0..4 {
            // Actor 1 is behind cover. Neither has a combat target yet.
            let mut candidates = [
                (3, 10., &people[0]),
                (3, if turn % 2 == 0 { 20. } else { 5. }, &people[1]),
            ];
            order_threats(&mut candidates, turn);
            let pick = nvv_game::combat::opponent(&candidates, turn, |p| p.0 < 3, |_| true).unwrap();
            rays.push(pick.2.id);
        }
        assert_eq!(rays, [1, 2, 1, 2]);
    }

    #[test]
    fn full_slice_checks_every_attacker_even_when_distances_change() {
        let people: Vec<_> = (1..MAX_PEOPLE as u32).map(actor).collect();
        let mut checked = [false; MAX_PEOPLE];
        for turn in 0..=people.len() {
            let mut candidates: Vec<_> = people.iter().rev()
                .map(|p| (1, ((turn + p.id as usize) % people.len()) as f32, p))
                .collect();
            order_threats(&mut candidates, turn);
            let pick = nvv_game::combat::opponent(&candidates, turn, |p| p.0 < 3, |_| true).unwrap();
            if turn == 0 {
                assert_eq!(pick.1, 0.0);
            } else {
                checked[pick.2.id as usize] = true;
            }
        }
        assert!(checked[1..].iter().all(|seen| *seen));
    }

    #[test]
    fn each_observer_checks_every_opponent_under_the_two_pair_budget() {
        let mut scan = FightScan::default();
        let mut seen = [[false; 6]; 3];
        let mut people = [actor(0), actor(1), actor(2)];
        let ids = [0, 1, 2, 3, 4, 5];
        for r in 0..18 {
            // The player sight cache can change the order every slice.
            people.rotate_left(r % 3);
            scan.begin(&people);
            for i in scan.order(&people).take(PAIR_BUDGET) {
                let id = people[i].id;
                let turn = scan.advance(id);
                let target = nvv_game::combat::opponent(&ids, turn, |_| false, |_| true).unwrap();
                seen[id as usize][*target] = true;
            }
        }
        assert_eq!(seen, [[true; 6]; 3]);
    }

    #[test]
    fn unserved_observers_keep_their_place_across_reorders() {
        let mut scan = FightScan::default();
        let mut people = [actor(0), actor(1), actor(2), actor(3)];
        let mut checked = [false; 4];
        for r in 1..=4 {
            people.rotate_left(r % 4);
            scan.begin(&people);
            for i in scan.order(&people).take(PAIR_BUDGET) {
                let id = people[i].id;
                scan.advance(id);
                checked[id as usize] = true;
            }
        }
        assert!(checked.into_iter().all(|v| v), "{checked:?}");
    }

    #[test]
    fn crowd_turnover_cannot_displace_waiting_observers_or_reuse_a_departed_turn() {
        let mut scan = FightScan::default();
        let mut people: Vec<_> = (0..24).map(actor).collect();
        let mut checked = [0; 22];
        for r in 0..48 {
            people[22] = actor(100 + r * 2);
            people[23] = actor(101 + r * 2);
            scan.begin(&people);
            for i in scan.order(&people).take(PAIR_BUDGET) {
                let turn = scan.advance(people[i].id);
                if i < 22 {
                    assert_eq!(turn, checked[i]);
                    checked[i] += 1;
                } else {
                    assert_eq!(turn, 0);
                }
            }
            assert!(scan.visits.len() <= MAX_PEOPLE);
        }
        assert!(checked.iter().all(|n| *n >= 2), "{checked:?}");
        scan.begin(&[]);
        assert!(scan.visits.is_empty());
        scan.begin(&people);
        assert_eq!(scan.advance(people[0].id), 0);
    }
}
