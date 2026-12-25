//! Sunny Smiles and the Goodsprings geckos, frame by frame through the production fight:
//! NVForever's detection (the player measured, the NPC pairs, the round settled with its
//! hits, allies and alarms) picks who fights whom, `nvv_game::combat::Combat::update`
//! moves, aims and fires (its fire clock, facing, spread cone and magazine), and each shot
//! or blow that reaches its mark is dealt by the same rules as the game (`hitrules`: the
//! weapon damage formula with skill, condition, criticals, armour and body part). Nothing
//! forces a hit, a position or a stage at the first den. The player only walks.
//! The follow-up at wells two and three isolates scripts with controlled hits.
//!
//! The glue between them follows `World::npc_status` (shown actors, `Combat::rivals`, the
//! active weapon, `World::npc_combat_style`), `World::detection_frame`,
//! `World::register_npc_weapon` and the NPC hits in `World::fight_frame` (src/world.rs):
//! change those and this together.

use crate::{gameai, gamecombat::npcsense, hitrules};
use fnv_sim::FormId;
use glam::Vec3;
use nvv_game::arms::Arms;
use nvv_game::combat::Combat;
use nvv_render::actors::ActorSet;
use std::collections::HashMap;
use std::path::Path;

const DT: f32 = 1.0 / 30.0;
/// Enabled actors this near the den take part (the geckos of both nests).
const AROUND: f32 = 4500.0;
/// The player stops this far short of the den.
const STOP_SHORT: f32 = 1300.0;

/// A seeded uniform roll in [0, 1) (the game's rolls come from its own generator).
struct Rolls(u64);

impl Rolls {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32) / (1u64 << 24) as f32
    }
}

/// What one shot or blow did, for the log and the checks.
#[derive(Debug)]
#[allow(dead_code)]
struct Blow {
    at: f32,
    by: u32,
    on: u32,
    shot: bool,
    landed: bool,
    part: String,
    dealt: f32,
    died: bool,
}

/// What the den fight and the rest of the quest came to: compared between a run straight
/// through and one saved and loaded in the middle of the den fight.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    /// The den's fighters that died (references, sorted).
    pub deaths: Vec<u32>,
    pub sunny_alive: bool,
    /// The quest's stage once the den is clear, and Sunny's package after.
    pub stage: u32,
    pub package: Option<u32>,
    /// Combat targets held after the fight (Sunny's, and any living fighter's).
    pub targets: Vec<(u32, u32)>,
}

/// A fresh fight layer, as World makes it (and makes it again after a load).
fn new_combat(cooked: &Path) -> Combat {
    let mut combat = Combat::new();
    combat.arms = Arms::load(cooked);
    combat.creature_catalogue = nvv_game::creature_attacks::Catalogue::load(cooked);
    if let Ok(rd) = std::fs::read_dir(cooked.join("actors").join("bodyparts")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().replace(".txt", ".nvb");
            if let Ok(t) = std::fs::read_to_string(e.path()) {
                combat.parts.insert(name, nvv_game::vats::parse_parts(&t));
            }
        }
    }
    combat.rules_decide = true;
    combat.detect_live = true;
    combat
}

/// The game saved and loaded as World::write_slot / the load path do it: the `nvf.json`
/// payload (`Game::snapshot` through serde_json) restored over the same records.
fn save_and_load(game: &mut fnv_game::Game<'static>) -> usize {
    let bytes = serde_json::to_vec(&game.snapshot()).expect("encode save");
    let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&bytes).expect("decode save");
    let world = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
    *game = fnv_game::Game::restore(game.data, world, game.cfg, &snap).unwrap();
    bytes.len()
}

/// `reload`: the game is saved and loaded at the first blow that lands in the den, and the
/// fight goes on from the loaded game with a fresh fight layer and AI (as after a load).
pub fn live_fight(cooked: &Path, game: &mut fnv_game::Game<'static>, ai: &mut gameai::GameAi, sunny: FormId, foe: FormId, reload: bool) -> Outcome {
    let (cd, stale) = hitrules::CombatData::load(&cooked.join("combat")).expect("cooked combat rules");
    assert!(stale.is_empty(), "combat data cooked before this build: {stale:?}");
    let mut actors = ActorSet::headless(cooked).expect("cooked actors");
    let slot = |a: &ActorSet, id: FormId| a.placed.iter().position(|p| p.form_id == id.0).unwrap_or_else(|| panic!("{id:?} not placed"));
    let (si, gi) = (slot(&actors, sunny), slot(&actors, foe));
    // Sunny was placed in the saloon and walked out: the world moves an actor's place
    // with NVForever's (World::npc_cells).
    let place = actors.placed[gi].place;
    actors.placed[si].place = place;
    let den = Vec3::from(game.world.peek(foe).unwrap().pos);
    // Who is here: Sunny and every actor the game has enabled and alive near the den, at
    // the place the game has it (the cooked set hides the initially disabled).
    let mut fighters: Vec<(usize, FormId)> = vec![(si, sunny)];
    for i in 0..actors.placed.len() {
        let id = FormId(actors.placed[i].form_id);
        let here = i != si && actors.placed[i].place == place && game.present(id) && !game.is_dead(id);
        let at = game.world.peek(id).map(|s| (Vec3::from(s.pos), s.rot[2]));
        match at.filter(|(p, _)| here && p.distance(den) < AROUND) {
            Some((pos, heading)) => {
                actors.states[i].pos = pos;
                actors.states[i].rot_z = heading;
                actors.hidden.remove(&i);
                fighters.push((i, id));
            }
            None => {
                actors.hidden.insert(i);
            }
        }
    }
    actors.hidden.remove(&si);
    assert!(fighters.iter().any(|f| f.1 == foe), "the first gecko should be enabled");
    for &(i, _) in &fighters {
        let model = actors.placed[i].model.clone();
        assert!(actors.headless_model(&model), "no cooked model {model}");
    }
    if let Some((feet, heading)) = ai.feet(sunny.0) {
        actors.states[si].pos = Vec3::from(feet);
        actors.states[si].rot_z = heading;
    }
    let name = |a: &ActorSet, i: usize| format!("{}@{:X}", a.placed[i].name, a.placed[i].form_id);
    eprintln!(
        "live: Sunny at {:?}, {:.0} from the first gecko; {} others here: {:?}",
        actors.states[si].pos,
        actors.states[si].pos.distance(den),
        fighters.len() - 1,
        fighters[1..].iter().map(|&(i, _)| (name(&actors, i), actors.states[i].pos.distance(den) as i32)).collect::<Vec<_>>()
    );

    let mut nav = nvv_game::nav::NavWorld::new(cooked);
    nav.sync = true;
    nav.update(place, actors.states[si].pos, &|_| {});
    let mut combat = new_combat(cooked);
    let idles = nvv_game::idleplay::IdleClips::load(cooked);
    // The player walks on from the well toward the den as a pad held forward would (the
    // walk's 150 units a second) and stops short of it: Sunny goes by her own packages.
    let mut player = Vec3::from(game.world.peek(FormId::PLAYER_REF).unwrap().pos);
    let den_cell = game.world.peek(foe).unwrap().cell;
    let worldspace = match place {
        nvv_cooked::interiors::Place::Exterior(w) => w,
        nvv_cooked::interiors::Place::Interior(_) => panic!("the den is outdoors"),
    };
    let quest = game.data.by_edid("VCG02").unwrap();
    let stage = |g: &mut fnv_game::Game<'static>| g.quest(quest).stages_done.iter().copied().max().unwrap_or(0);
    let stage0 = stage(game);
    let mut roster = [(sunny.0, actors.states[si].pos.to_array(), false)];

    let mut rolls = Rolls(0x5eed_0f_5a11);
    let mut blows: Vec<Blow> = Vec::new();
    let mut held: HashMap<u32, Option<u32>> = HashMap::new();
    let mut died: HashMap<u32, f32> = HashMap::new();
    let mut scan = npcsense::FightScan::default();
    let (mut people, mut detect_log, mut flee_checks) = (Vec::new(), Vec::new(), hitrules::FleeChecks::new());
    let mut hits_to_react: Vec<(u32, u32, [f32; 3])> = Vec::new();
    let mut settle = false;
    let mut player_bites = 0;
    let mut t = 0.0f32;
    let sunny_hp0 = game.actor_value_now(sunny, 16);
    let mut last_pkg = None;
    let mut quiet_since: Option<f32> = None;
    let mut reloaded = false;
    for n in 0..30 * 150 {
        let to = (den - player).truncate();
        let walking = to.length() > STOP_SHORT;
        if walking {
            let step = to.normalize() * (150.0 * DT).min(to.length() - STOP_SHORT);
            player += step.extend(0.0);
            if let Some(z) = nav.height_at(player + Vec3::Z * 200.0) {
                player.z = z;
            }
            game.set_actor_place(FormId::PLAYER_REF, den_cell, player.to_array(), to.x.atan2(to.y)).unwrap();
        }
        let me = npcsense::PlayerSense { feet: player.to_array(), exterior: true, light: 100., moving: walking, ..Default::default() };
        let eye = player + Vec3::Z * 120.0;
        // Her packages walk her while she is not fighting (the AI's area follows the player).
        if !combat.fighting(sunny.0) && !actors.states[si].dead {
            let (px, py) = fnv_world::cell_of(player.x, player.y);
            if ai.want(gameai::Area::Ext(worldspace, px, py), false) {
                roster[0].1 = ai.feet(sunny.0).map_or(roster[0].1, |f| f.0);
                ai.enter(game, &roster, false).unwrap();
            }
            ai.step(game, DT);
            if let Some((feet, heading)) = ai.feet(sunny.0) {
                actors.states[si].pos = Vec3::from(feet);
                actors.states[si].rot_z = heading;
            }
        }
        let pkg = game.extra.get(&sunny).and_then(|e| e.current_package);
        if pkg != last_pkg {
            last_pkg = pkg;
            eprintln!("{t:.2}s Sunny package {:?}, stage {}", pkg.map(|p| game.data.name(p)), stage(game));
        }
        // NVForever's detection, a round every 0.5 s as the world runs it in turn.
        if n % 15 == 0 {
            let seen = |i: usize, a: &ActorSet| {
                let s = a.states[i];
                let (_, height) = a.movement_body_size(i);
                npcsense::Seen {
                    id: a.placed[i].form_id,
                    feet: s.pos.to_array(),
                    eyes: (s.pos + Vec3::Z * (height * 0.9)).to_array(),
                    facing: [s.rot_z.sin(), s.rot_z.cos()],
                    clear: true,
                }
            };
            people = fighters.iter().filter(|&&(i, _)| !actors.states[i].dead).map(|&(i, _)| seen(i, &actors)).collect();
            // World::detect_slice: the player measured, then the NPC pairs.
            let mut bands = Vec::new();
            npcsense::measure_player(game, &me, &people, &mut bands, &mut detect_log, &mut |_| {});
            scan.begin(&people);
            npcsense::sense_fighters(game, &me, &people, &people, &mut scan, |_, _| true, |_| me.light);
            game.end_detection_round();
            combat.detect = bands.into_iter().collect();
            settle = true;
        }
        // World::detection_frame: the round settles, with the hits since the last.
        if settle {
            settle = false;
            let fighting = npcsense::settle_round(Some(&cd), game, &people, &hits_to_react, &mut flee_checks, &mut detect_log, &mut |_| {});
            hits_to_react.clear();
            combat.sync_player_fights(|r| game.combat_target_of(FormId(r)) == Some(FormId::PLAYER_REF), |_| {});
            for (r, foe, flees) in fighting {
                let Some(&(i, id)) = fighters.iter().find(|f| f.1 .0 == r) else { continue };
                if flees {
                    if let Some(&(j, _)) = fighters.iter().find(|f| f.1 .0 == foe) {
                        combat.flee_from.insert(r, j);
                    }
                    combat.begin_flight(r);
                    continue;
                }
                combat.track_player_fight(r);
                if !held.contains_key(&r) {
                    let weapon = game.held_weapon(id).filter(|(_, hp)| *hp > 0.0).map(|(w, _)| w.0);
                    let gun = take_up(cooked, &cd, game, &mut combat, &mut actors, ai.cannot_walk.contains(&r), &idles, id, i, si, weapon);
                    combat.arms.hostile.insert(r, gun);
                    combat.peaceful.remove(&r);
                    held.insert(r, weapon);
                    eprintln!("{t:.2}s {} fights the player with {gun:?}", name(&actors, i));
                }
            }
            for l in detect_log.drain(..) {
                eprintln!("{t:.2}s {l}");
            }
        }
        // Who fights whom (World::npc_status): NVForever's combat target, the active weapon.
        let old = std::mem::take(&mut combat.rivals);
        for &(i, id) in &fighters {
            if actors.states[i].dead || game.is_dead(id) {
                continue;
            }
            let Some(target) = game.combat_target_of(id).filter(|t| *t != FormId::PLAYER_REF) else { continue };
            let Some(&(j, _)) = fighters.iter().find(|f| f.1 == target) else { continue };
            if game.is_dead(target) || actors.states[j].dead {
                continue;
            }
            let weapon = combat.committed_weapon(id.0).or_else(|| {
                game.held_weapon(id).filter(|(w, hp)| *hp > 0.0 && game.world.forms.item(*w).is_some_and(|it| !it.not_for_npcs)).map(|(w, _)| w.0)
            });
            if old.get(&id.0).map(|p| p.1) != Some(weapon) {
                held.insert(id.0, weapon);
                let gun = take_up(cooked, &cd, game, &mut combat, &mut actors, ai.cannot_walk.contains(&id.0), &idles, id, i, j, weapon);
                eprintln!("{t:.2}s {} fights {} with {gun:?}, cone {:?}", name(&actors, i), name(&actors, j), combat.cones.get(&id.0));
            }
            combat.rivals.insert(id.0, (j, weapon));
        }
        let ground = |x: f32, y: f32| nav.height_at(Vec3::new(x, y, player.z + 400.0));
        let mut ev = combat.update(&mut actors, place, eye, Vec3::Y, player, None, DT, &ground, Some(&nav), &mut |_, _| true, &mut |_, _| true);
        if n % 60 == 0 {
            let s = actors.states[si];
            let foes: Vec<String> = fighters[1..]
                .iter()
                .filter(|&&(i, _)| !actors.states[i].dead)
                .map(|&(i, _)| format!("{:X} {:?} {:.0}/{:.0}", actors.placed[i].form_id, actors.states[i].clip, actors.states[i].pos.distance(s.pos), actors.states[i].pos.distance(player)))
                .collect();
            eprintln!("{t:.2}s trace: Sunny {:?} at {:?}, target {:?}; alive (to Sunny/player): {foes:?}", s.clip, s.pos.truncate(), game.combat_target_of(sunny));
        }
        for (who, dmg) in &ev.bites {
            eprintln!("{t:.2}s {who} bites the player for {dmg:.1}, player health {:.0}", combat.health);
        }
        player_bites += ev.bites.len();
        // Each shot or blow that reached its mark is dealt by the game's rules
        // (World::fight_frame): a traced shot at the body part its line meets.
        for h in std::mem::take(&mut ev.npc_hits) {
            let (pick_roll, roll) = (rolls.next(), rolls.next());
            let (attacker, target) = (actors.placed[h.attacker].form_id, actors.placed[h.target].form_id);
            let traced = h.trace.and_then(|(o, p)| combat.part_hit(&mut actors, h.target, o, p - o)).map(|p| (p.name.clone(), p.mult));
            let (part, mult) = traced.unwrap_or_else(|| {
                if h.shot {
                    ("Torso".into(), 1.0)
                } else {
                    let parts = combat.parts.get(&actors.placed[h.target].skeleton).filter(|p| !p.is_empty());
                    (parts.map(|p| p[(pick_roll * p.len() as f32) as usize % p.len()].name.clone()).unwrap_or_else(|| "Torso".into()), 1.0)
                }
            });
            let mut blow = Blow { at: t, by: attacker, on: target, shot: h.shot, landed: h.raw > 0.0, part: part.clone(), dealt: 0.0, died: false };
            if h.raw > 0.0 && !game.is_dead(FormId(target)) {
                let dealt = h.weapon.and_then(|w| {
                    let hit = hitrules::Hit { attacker, weapon: w, mods: 0, ammo: None, target, part: &part, part_mult: mult, projectiles: 1, sneak: false, in_vats: false, roll, unaware: false, scale: 1.0, blocking: false, from_front: false, is_power: h.power };
                    hitrules::weapon_hit(&cd, game, &hit, &mut |_| {})
                });
                let dealt = dealt.or_else(|| hitrules::blow_on(&cd, game, attacker, target, h.raw, &part, false, h.power));
                if let Some(d) = dealt {
                    blow.dealt = d.view.dealt;
                    blow.died = d.view.died;
                    let state = &mut actors.states[h.target];
                    combat.apply_npc_damage(target, h.target, state, d.view.health, d.view.max, d.view.died);
                    if d.view.died {
                        died.insert(target, t);
                        ai.drop_actor(target);
                    }
                    // Keep the real aggressor for retaliation and calls for help; the round
                    // settles at once after a hit (World::detection_frame).
                    hits_to_react.extend(h.reaction(target, attacker, actors.states[h.attacker].pos, d.view.died));
                    settle = true;
                }
            }
            eprintln!("{t:.2}s {blow:?}");
            blows.push(blow);
        }
        // Saved and loaded mid-fight: everything New Vitas keeps outside the save starts
        // again from the loaded game (World::load_slot rebuilds the fight, the AI area and
        // the drawn actors from it).
        if reload && !reloaded && blows.iter().any(|b| b.landed) {
            reloaded = true;
            for &(i, id) in &fighters {
                if !actors.states[i].dead && combat.fighting(id.0) {
                    let s = actors.states[i];
                    ai.hand_back(game, id.0, s.pos.to_array(), s.rot_z);
                }
            }
            let before: Vec<(u32, bool, f64, Option<FormId>)> = fighters.iter().map(|&(_, id)| (id.0, game.is_dead(id), game.actor_value_now(id, 16), game.combat_target_of(id))).collect();
            let size = save_and_load(game);
            let after: Vec<(u32, bool, f64, Option<FormId>)> = fighters.iter().map(|&(_, id)| (id.0, game.is_dead(id), game.actor_value_now(id, 16), game.combat_target_of(id))).collect();
            eprintln!("{t:.2}s saved and loaded mid-fight ({size} bytes): before {before:X?}, after {after:X?}");
            for (b, a) in before.iter().zip(&after) {
                assert_eq!((b.0, b.1, b.2), (a.0, a.1, a.2), "deaths and health survive the load");
            }
            combat = new_combat(cooked);
            *ai = gameai::GameAi::load(cooked).expect("Vita navmesh");
            for &(i, id) in &fighters {
                let st = &mut actors.states[i];
                if let Some(s) = game.world.peek(id) {
                    st.pos = Vec3::from(s.pos);
                    st.rot_z = s.rot[2];
                }
                st.dead = game.is_dead(id);
                st.health = game.actor_value_now(id, 16) as f32;
                st.anim_t = 0.0;
            }
            held.clear();
            scan = npcsense::FightScan::default();
            people.clear();
            flee_checks = hitrules::FleeChecks::new();
            hits_to_react.clear();
            settle = false;
            last_pkg = None;
            game.tick();
            game.events.clear();
            t += DT;
            continue;
        }
        // The fight moves its fighters; the game and the AI go on from where it leaves them.
        for &(i, id) in &fighters {
            if !actors.states[i].dead && combat.fighting(id.0) {
                let s = actors.states[i];
                ai.hand_back(game, id.0, s.pos.to_array(), s.rot_z);
            }
        }
        game.tick();
        game.events.clear();
        t += DT;
        // Done when nobody has fought for a while after the first death.
        let busy = fighters.iter().any(|&(i, id)| !actors.states[i].dead && combat.fighting(id.0));
        quiet_since = if busy || died.is_empty() { None } else { quiet_since.or(Some(t)) };
        if quiet_since.is_some_and(|q| t > q + 5.0) {
            break;
        }
    }
    let shots: Vec<&Blow> = blows.iter().filter(|b| b.by == sunny.0 && b.shot).collect();
    let on_sunny = blows.iter().filter(|b| b.on == sunny.0).count();
    eprintln!(
        "live: {:.1}s, {} shots by Sunny ({} landed), {on_sunny} blows on Sunny, {player_bites} on the player, deaths {:?}, Sunny health {:.0} of {:.0}, stage {} -> {}",
        t,
        shots.len(),
        shots.iter().filter(|b| b.landed).count(),
        died.iter().map(|(r, at)| (format!("{r:X}"), (*at * 100.0).round() / 100.0)).collect::<Vec<_>>(),
        game.actor_value_now(sunny, 16),
        sunny_hp0,
        stage0,
        stage(game)
    );
    // The first gecko attacks and Sunny, who fights by her own detection and allies' call,
    // kills it with her own rifle's real shots.
    let first_death = *died.get(&foe.0).expect("the first gecko should die by Sunny's shots");
    assert!(game.is_dead(foe) && !game.is_dead(sunny));
    let first_shot = shots.first().expect("Sunny never fired").at;
    assert!(first_shot < first_death);
    let last = game.extra[&foe].last_hit.unwrap();
    assert_eq!(last.attacker, Some(sunny));
    assert_eq!(last.weapon.map(|w| w.0), held.get(&sunny.0).copied().flatten());
    // No blow after its victim's death, and every landed shot did damage.
    for b in &blows {
        assert!(died.get(&b.on).is_none_or(|&d| b.at <= d), "{b:?} after its target died");
        assert!(!b.landed || b.dealt > 0.0 || died.get(&b.on).is_some_and(|&d| b.at >= d), "{b:?} dealt nothing");
    }
    // The fight is over: nobody fights, Sunny holds no dead target.
    assert!(fighters.iter().all(|&(i, id)| actors.states[i].dead || !combat.fighting(id.0)), "a fight is still on");
    game.settle_awareness();
    assert!(game.combat_target_of(sunny).is_none_or(|t| !game.is_dead(t)));
    // Sunny goes back to her quest package from where the fight left her.
    let after = actors.states[si].pos;
    for _ in 0..30 * 10 {
        ai.step(game, DT);
        game.tick();
        game.events.clear();
    }
    let pkg = game.extra.get(&sunny).and_then(|e| e.current_package);
    eprintln!("live: after the fight Sunny runs {:?} at {:?} ({:.0} from where she fought), stage {}", pkg.map(|p| game.data.name(p)), ai.feet(sunny.0).map(|f| f.0), ai.feet(sunny.0).map_or(0.0, |f| Vec3::from(f.0).distance(after)), stage(game));
    assert!(pkg.is_some(), "Sunny should be back on a package");
    // Every gecko of the den fell to the fight, and the quest's own script moved on.
    for &(i, id) in &fighters[1..] {
        assert!(died.contains_key(&id.0) && game.is_dead(id), "{} should have fallen", name(&actors, i));
    }
    assert!(stage(game) > stage0, "the quest should go on once the den is clear");
    assert!(!game.awareness.state(sunny).in_combat(), "Sunny should be out of combat");
    assert!(!reload || reloaded, "the fight was never saved and loaded");
    let mut deaths: Vec<u32> = died.keys().copied().collect();
    deaths.sort_unstable();
    let targets = fighters.iter().filter(|&&(_, id)| !game.is_dead(id)).filter_map(|&(_, id)| game.combat_target_of(id).map(|t| (id.0, t.0))).collect();
    let outcome = Outcome { deaths, sunny_alive: !game.is_dead(sunny), stage: stage(game) as u32, package: pkg.map(|p| p.0), targets };

    follow_wells(&cd, game, sunny, &mut rolls);
    outcome
}

fn finish_lines(game: &mut fnv_game::Game<'_>) {
    for _ in 0..48 {
        if game.menu == Some(fnv_game::game::menus::MESSAGE) {
            game.close_menu();
        }
        let Some(line) = game.dialogue.as_ref().and_then(|d| d.line.as_ref()) else { break };
        eprintln!("line {:?}", line.info);
        assert!(game.skip_response());
    }
    eprintln!("choices {:?}", game.dialogue_choices().iter().map(|c| (c.info, game.data.name(c.topic))).collect::<Vec<_>>());
}

fn follow_wells(cd: &hitrules::CombatData, game: &mut fnv_game::Game<'static>, sunny: FormId, rolls: &mut Rolls) {
    let quest = game.data.by_edid("VCG02").unwrap();
    let settler = game.world.placed.by_edid("VCG02GSSettlerREF").unwrap();
    let player = FormId::PLAYER_REF;
    if game.dialogue.is_none() {
        game.start_dialogue(sunny, None).expect("Sunny greets after the first den");
    }
    finish_lines(game);
    let ammo_reward = FormId(0x4240);
    let initial = game.world.item_count(player, ammo_reward).unwrap();
    let more = game.dialogue_choices().iter().position(|c| c.info == FormId(0x10a1eb)).expect("accept the other wells");
    game.choose(more).unwrap();
    finish_lines(game);
    assert!(game.quest(quest).objectives[&40].completed);
    assert!(game.present(settler));
    assert_eq!(game.world.item_count(player, ammo_reward).unwrap() - initial, 60);
    // Replay the loss branch from a mid-quest snapshot. The restored game
    // must keep the original spawns, script locals, objectives and ammo.
    {
        // Round-trip the same nvf.json payload written by World::write_slot.
        let bytes = serde_json::to_vec(&game.snapshot()).expect("encode quest save");
        let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&bytes).expect("reload quest save");
        eprintln!("mid-quest nvf.json {} bytes", bytes.len());
        let world = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
        let mut back = fnv_game::Game::restore(game.data, world, game.cfg, &snap).unwrap();
        assert_eq!(back.world.item_count(player, ammo_reward).unwrap(), initial + 60);
        clear_wells(cd, &mut back, sunny, &mut Rolls(rolls.0), false);
    }
    clear_wells(cd, game, sunny, rolls, true);
}

fn clear_wells(cd: &hitrules::CombatData, game: &mut fnv_game::Game<'static>, sunny: FormId, rolls: &mut Rolls, rescue: bool) {
    let quest = game.data.by_edid("VCG02").unwrap();
    let settler = game.world.placed.by_edid("VCG02GSSettlerREF").unwrap();
    let player = FormId::PLAYER_REF;
    let ammo_reward = FormId(0x4240);
    let water = game.data.by_edid("WaterPurified").unwrap();
    let town = game.data.by_edid("RepNVGoodsprings").unwrap();
    let fame = |g: &fnv_game::Game<'_>| g.player.reputation.get(&town).map_or(0.0, |v| v[1]);
    let bottles = game.world.item_count(player, water).unwrap();
    let standing = fame(game);
    eprintln!("rescue {rescue}, settler {:?}, weapon {:?}", settler, game.held_weapon(player));
    let (rifle, _) = game.held_weapon(player).expect("tutorial weapon");
    let ammo = cd.forms.ammo_for(rifle, |a| game.world.item_count(player, a).unwrap_or(0) > 0).unwrap();
    // Exercise the real record conditions and hit/death scripts of the remaining wells.
    // These are controlled torso hits, separate from the real-time den encounter above.
    for well in [2, 3] {
        for index in 1..=3 {
            let name = format!("VFreeformGoodspringsWell{well}Gecko{index}REF");
            let id = game.world.placed.by_edid(&name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(game.present(id) && !game.is_dead(id), "{name} unavailable");
            // The original reference scripts call ResetHealth before intervention.
            // A real player OnHit on one gecko changes vulnerability for the group.
            let bite = |game: &mut fnv_game::Game<'static>| {
                let hp = game.actor_value_now(settler, fnv_game::actor_values::HEALTH);
                let (base, _) = game.creature_attack(id).expect("well gecko attack");
                let hit = hitrules::blow_on(cd, game, id.0, settler.0, base as f32, "Torso", false, false).unwrap();
                assert!(hit.view.dealt > 0.0);
                game.frames(2);
                hp - game.actor_value_now(settler, fnv_game::actor_values::HEALTH)
            };
            if well == 3 && index == 1 {
                assert_eq!(bite(game), 0.0, "protected settler must recover before the first intervention");
            }
            if well == 3 && index == 2 {
                assert!(bite(game) > 0.0, "the previous gecko's OnHit should release the settler's protection");
                if !rescue {
                    for _ in 0..64 {
                        if game.is_dead(settler) { break; }
                        game.frames(30);
                        bite(game);
                    }
                    assert!(game.is_dead(settler));
                }
            }
            for _ in 0..12 {
                let hit = hitrules::Hit {
                    attacker: player.0, weapon: rifle.0, ammo: Some(ammo.0), mods: 0, target: id.0,
                    part: "Torso", part_mult: 1.0, projectiles: 1, sneak: false, in_vats: false,
                    roll: rolls.next(), unaware: false, scale: 1.0, blocking: false, from_front: false, is_power: false,
                };
                let result = hitrules::weapon_hit(cd, game, &hit, &mut |_| {}).expect("rifle damage").view;
                game.frames(12);
                if result.died { break; }
            }
            assert!(game.is_dead(id), "{name} survived");
            let completed = game.quest(quest).objectives[&50].completed;
            eprintln!("{name} down, objective 50 completed {completed}");
            assert_eq!(completed, well == 3 && index == 3);
        }
    }
    assert_eq!(!game.is_dead(settler), rescue);
    game.settle_awareness();
    if rescue {
        assert!(game.present(settler));
        // INFO 0010B3D6 is a Goodbye greeting spoken in the world. The
        // reward runs at the end of the line, outside the dialogue menu.
        let greeting = game.start_dialogue(settler, None).expect("survivor greeting");
        assert_eq!(greeting, FormId(0x10b3d6));
        for _ in 0..900 {
            if !game.is_greeting_player(settler) { break; }
            game.frames(1);
        }
        assert!(!game.is_greeting_player(settler));
    }
    assert_eq!(game.world.item_count(player, water).unwrap() - bottles, if rescue { 3 } else { 0 });
    assert_eq!(fame(game) > standing, rescue);
    eprintln!("rescue {rescue}, purified water +{}, fame delta {}", game.world.item_count(player, water).unwrap() - bottles, fame(game) - standing);
    let caps = FormId(0xf);
    let before = game.world.item_count(player, caps).unwrap();
    game.settle_awareness();
    if game.dialogue.is_none() {
        game.start_dialogue(sunny, None).expect("return to Sunny");
    }
    finish_lines(game);
    let reward = game.world.item_count(player, caps).unwrap() - before;
    eprintln!("Sunny reward {reward} caps");
    assert_eq!(reward, 50);
    assert!(game.quest(quest).objectives[&60].completed);
    let campfire = game.data.by_edid("VCG03").unwrap();
    let next = game.dialogue_choices().iter().position(|c| c.info == FormId(0x15d97e)).expect("accept campfire training");
    game.choose(next).unwrap();
    finish_lines(game);
    assert!(game.quest(quest).completed);
    assert!(game.quest(campfire).stages_done.contains(&10));
    assert_eq!(game.world.item_count(player, caps).unwrap() - before, 50, "reward paid only once");
    eprintln!("VCG02 complete, VCG03 stage 10");

    // Isolated inventory check after the quest. Use real 5.56 mm records.
    if !rescue { return; }
    // The settler has no plain rounds. Supplying only HP must select both
    // of its modifiers, while an explicit player round overrides inventory.
    let hp = FormId(0x13e441);
    assert_eq!(game.world.item_count(settler, ammo_reward).unwrap(), 0);
    game.world.add_item(settler, hp, 1).unwrap();
    let effects = hitrules::shot_effects(&cd.forms, game, settler, rifle, None);
    assert_eq!(fnv_combat::damage::apply_effects(20.0, &effects, "Damage Mod"), 35.0);
    assert_eq!(fnv_combat::damage::apply_effects(2.0, &effects, "DT Mod"), 6.0);
    let explicit = hitrules::shot_effects(&cd.forms, game, player, rifle, Some(hp.0));
    assert_eq!(fnv_combat::damage::apply_effects(20.0, &explicit, "Damage Mod"), 35.0);
    game.world.add_item(settler, ammo_reward, 1).unwrap();
    assert!(hitrules::shot_effects(&cd.forms, game, settler, rifle, None).is_empty());
}

/// A fighter takes up its fight with `weapon` against actor `j` (World::npc_status's
/// changes and World::npc_takes_up_fight): its gun's cone and pacing, its combat style
/// whoever the target, else its natural attack. Back: the gun it fights with.
#[allow(clippy::too_many_arguments)]
fn take_up(
    cooked: &Path,
    cd: &hitrules::CombatData,
    game: &mut fnv_game::Game<'static>,
    combat: &mut Combat,
    actors: &mut ActorSet,
    cannot_walk: bool,
    idles: &nvv_game::idleplay::IdleClips,
    id: FormId,
    i: usize,
    j: usize,
    weapon: Option<u32>,
) -> Option<u32> {
    let gun = weapon.filter(|&w| register_npc_weapon(cooked, cd, combat, w));
    match gun.and_then(|w| hitrules::npc_cone(cd, game, id.0, w, false)) {
        Some(cone) => combat.cones.insert(id.0, cone),
        None => combat.cones.remove(&id.0),
    };
    combat.delay_mult.insert(id.0, hitrules::semi_auto_delay_mult(game, id.0));
    // The combat style, whoever the target (World::npc_combat_style).
    if !cannot_walk {
        combat.tactics.entry(id.0).or_insert_with(|| nvv_game::tactics::Fighter::new(hitrules::combat_tactics(game, id.0)));
    }
    combat.strikers.entry(id.0).or_insert_with(|| nvv_game::tactics::Striker::new(hitrules::melee_style(Some(cd), game, id.0, gun)));
    if gun.is_none() {
        let p = &actors.placed[i];
        let forward = actors.forward.get(&p.skeleton).copied().zip(actors.forward.get(&actors.placed[j].skeleton).copied());
        if let Some(attack) = hitrules::natural_attack(game, id.0, idles.folder(&p.skeleton), p.scale, forward) {
            combat.natural_attacks.insert(id.0, attack);
        }
    }
    gun
}

/// As `World::register_npc_weapon` for a gun of the cooked arms list: its pacing, reach,
/// step clips and magazine from the record.
fn register_npc_weapon(cooked: &Path, cd: &hitrules::CombatData, combat: &mut Combat, id: u32) -> bool {
    const STEP_CLIPS: [&str; 4] = ["tp_forward", "tp_backward", "tp_left", "tp_right"];
    let Some(s) = cd.forms.weapons.get(&FormId(id)) else { return combat.arms.guns.contains_key(&id) };
    let Some(g) = combat.arms.guns.get_mut(&id) else { return false };
    if !g.paced {
        (g.paced, g.automatic, g.fire_rate, g.semi_delay) = (true, s.automatic, s.fire_rate, s.semi_auto_fire_delay);
        g.reach = hitrules::weapon_reach(cd, id);
        if let Some(def) = nvv_game::weapon::WeaponDef::load_id(cooked, id) {
            g.step_clips = STEP_CLIPS.map(|c| def.clips.get(c).cloned());
            combat.register_magazine(id, s, &def, &cd.tuning);
        }
    }
    true
}
