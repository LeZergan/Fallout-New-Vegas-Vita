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

/// CombatController::IsTargetUndetectable (fallout/ai/combatcontroller.cpp,
/// @fnv 0x009818b0) depends on the target. Reuse NVForever's pair detection
/// and faction rules for nearby combatants. Never substitute player LOS.
pub fn sense_fighters(
    g: &mut fnv_game::Game<'_>,
    me: &PlayerSense,
    observers: &[Seen],
    nearby: &[Seen],
    round: usize,
    mut clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
) {
    use fnv_game::detection::{Settings, Situation};
    let mut settings = None;
    let mut budget = 2;
    // fallout/ai/actor.cpp Actor::GetShouldAttackActor @fnv 0x008b06d0.
    // Test actual relations before spending sight rays. Requiring combat
    // here deadlocked encounters where neither side had started a fight.
    let mut candidates = Vec::with_capacity(nearby.len().min(24));
    for n in nvv_game::combat::observer_order(observers.len(), round) {
        let watcher = &observers[n];
        let id = FormId(watcher.id);
        if g.is_dead(id) || g.ai_off(id) || g.asleep(id) {
            continue;
        }
        let current = g.combat_target_of(id);
        if current == Some(FormId::PLAYER_REF) {
            continue;
        }
        candidates.clear();
        for other in nearby.iter().take(24) {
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
        candidates.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.id.cmp(&b.2.id))
        });
        if let Some(&(priority, d, other)) = nvv_game::combat::opponent(
            &candidates,
            round,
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
                light: me.light,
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
