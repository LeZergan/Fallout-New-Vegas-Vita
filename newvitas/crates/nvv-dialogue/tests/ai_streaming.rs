//! Exercise the Vita AI adapter on the host without linking Vita system calls.
fn now_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

#[path = "../../../src/gameai.rs"]
mod gameai;

use fnv_sim::FormId;
use std::path::{Path, PathBuf};

#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game and navmesh"]
fn sunny_walks_to_the_gecko_lookout() {
    let cooked = PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let forms = Box::leak(Box::new(forms));
    let refs = Box::leak(Box::new(refs));
    let data = Box::leak(Box::new(data));
    for blocked in [false, true] {
        check_sunny_route(&cooked, forms, refs, data, blocked, false, false);
    }
}

#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game and navmesh"]
fn sunny_fights_the_gecko_in_real_time() {
    let cooked = PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let forms = Box::leak(Box::new(forms));
    let refs = Box::leak(Box::new(refs));
    let data = Box::leak(Box::new(data));
    check_sunny_route(&cooked, forms, refs, data, false, true, false);
}

/// P0.1/P0.2: the same route saved and loaded in the middle of the den fight (the
/// `nvf.json` payload, restored over the same records) ends as the straight run does:
/// the same dead, Sunny alive, the same stage and package after, no combat target left,
/// and the wells, rescue and loss, rewards and campfire as before (`follow_wells` checks
/// each reward is paid once and the loss branch again from a mid-quest load).
#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game and navmesh"]
fn a_load_in_the_middle_of_the_den_fight_ends_as_the_straight_run() {
    let cooked = PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let forms = Box::leak(Box::new(forms));
    let refs = Box::leak(Box::new(refs));
    let data = Box::leak(Box::new(data));
    let straight = check_sunny_route(&cooked, forms, refs, data, false, true, false).expect("live run");
    let loaded = check_sunny_route(&cooked, forms, refs, data, false, true, true).expect("live run");
    eprintln!("straight {straight:?}\nloaded   {loaded:?}");
    assert_eq!(straight, loaded);
}

/// A follower put somewhere else at once (brought through a door with the player, a
/// MoveTo) walks on from there at once when the loaded area holds it, and is let go
/// otherwise (`GameAi::rejoin`, Actor::MoveActorAndFollowers @fnv 0x008ad1c0).
#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game and navmesh"]
fn a_follower_moved_into_the_loaded_area_walks_on_at_once() {
    let cooked = PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let (forms, refs, data) = (Box::leak(Box::new(forms)), Box::leak(Box::new(refs)), Box::leak(Box::new(data)));
    let world = fnv_sim::World::new(forms, refs, Default::default());
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    let mut game = fnv_game::Game::new(data, world, cfg);
    game.new_game();
    let sunny = refs.by_edid("SunnyRef").unwrap();
    let marker = |edid| refs.get(refs.by_edid(edid).unwrap()).unwrap();
    let bottles = marker("VCG02SunnyOutsideMarkerREF");
    let worldspace = refs.cell_world[&bottles.cell.unwrap()];
    game.set_actor_place(sunny, bottles.cell, bottles.pos, 0.0).unwrap();
    game.set_actor_place(FormId::PLAYER_REF, bottles.cell, bottles.pos, 0.0).unwrap();
    game.player_entered(bottles.cell);
    let mut ai = gameai::GameAi::load(&cooked).expect("Vita navmesh");
    let (cx, cy) = fnv_world::cell_of(bottles.pos[0], bottles.pos[1]);
    let start = std::time::Instant::now();
    while !ai.want(gameai::Area::Ext(worldspace.0, cx, cy)) {
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "Vita nav area did not load");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    ai.enter(&mut game, &[(sunny.0, bottles.pos, false)], false).unwrap();
    assert!(ai.feet(sunny.0).is_some(), "Sunny walks in the loaded area");
    let place = nvv_cooked::interiors::Place::Exterior(worldspace.0);
    // Put beside the player, a few steps on: she walks on from there in the same frame.
    let to = [bottles.pos[0] + 64.0, bottles.pos[1], bottles.pos[2]];
    game.set_actor_place(sunny, bottles.cell, to, 0.0).unwrap();
    assert!(ai.rejoin(&mut game, sunny.0, place, to));
    let (feet, _) = ai.feet(sunny.0).expect("walking again");
    assert!(fnv_ai::goal::dist(feet, to) < 64.0, "walks on from where she was put: {feet:?}");
    ai.step(&mut game, 1.0 / 30.0);
    assert!(ai.feet(sunny.0).is_some());
    // Put in a space the loaded area does not hold (an interior): let go until it loads.
    let saloon = nvv_cooked::interiors::Place::Interior(0x0010_4E80);
    assert!(!ai.rejoin(&mut game, sunny.0, saloon, to));
    assert!(ai.feet(sunny.0).is_none());
}

fn check_sunny_route(
    cooked: &Path,
    forms: &'static fnv_sim::FormStore,
    refs: &'static fnv_sim::RefTable,
    data: &'static fnv_game::GameData,
    blocked: bool,
    live: bool,
    reload: bool,
) -> Option<live::Outcome> {
    let world = fnv_sim::World::new(forms, refs, Default::default());
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    let mut game = fnv_game::Game::new(data, world, cfg);
    let sunny = refs.by_edid("SunnyRef").unwrap();
    let quest = data.by_edid("VCG02").unwrap();
    let marker = |edid| refs.get(refs.by_edid(edid).unwrap()).unwrap();
    let bottles = marker("VCG02SunnyOutsideMarkerREF");
    let well = marker("VCG02SunnyWellMarker1");
    let lookout = marker("VCG02SunnySneakMarkerREF");
    let worldspace = refs.cell_world[&bottles.cell.unwrap()];
    game.new_game();
    game.set_stage(data.by_edid("VCG01").unwrap(), 200);
    game.run_info(FormId(0x0010_4e7e), Some(sunny), false).unwrap();
    game.run_info(FormId(0x0010_a1e4), Some(sunny), false).unwrap();
    game.run_info(FormId(0x0010_a1e6), Some(sunny), false).unwrap();
    game.set_actor_place(sunny, bottles.cell, bottles.pos, 0.0).unwrap();
    let player = FormId::PLAYER_REF;
    game.set_actor_place(player, bottles.cell, bottles.pos, 0.0).unwrap();
    game.player_entered(bottles.cell);
    game.close_all_menus();
    game.run_info(FormId(0x0010_a1e5), Some(sunny), false).unwrap();
    if blocked {
        let to_well = FormId(0x0010_a21b);
        assert_eq!(game.evaluate_package(sunny), Some(to_well));
        game.block_package(sunny, to_well, 1.0);
    }

    let mut ai = gameai::GameAi::load(cooked).expect("Vita navmesh");
    let player_cell = |p: [f32; 3]| fnv_world::cell_of(p[0], p[1]);
    let (cx, cy) = player_cell(bottles.pos);
    let area = gameai::Area::Ext(worldspace.0, cx, cy);
    let start = std::time::Instant::now();
    while !ai.want(area) {
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "Vita nav area did not load");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut roster = [(sunny.0, bottles.pos, false)];
    eprintln!("blocked package in starting state: {blocked}. {}", ai.enter(&mut game, &roster, false).unwrap());
    let mut followed = false;
    let mut saw_greeting = false;
    let mut sneaked = false;
    let mut last = (None, 0);
    for _ in 0..30 * 160 {
        if game.menu == Some(fnv_game::game::menus::MESSAGE) {
            game.close_menu();
        }
        game.tick();
        let stage = game.quest(quest).stages_done.iter().copied().max().unwrap_or(0);
        if stage == 30 && !followed {
            game.set_actor_place(player, well.cell, well.pos, 0.0).unwrap();
            game.player_entered(well.cell);
            followed = true;
        }
        if let Some(talk) = &game.dialogue {
            saw_greeting |= talk.actor == sunny && talk.line.as_ref().is_some_and(|line| line.info == FormId(0x0010_a1ed));
        } else {
            let p = game.world.peek(player).unwrap().pos;
            let (px, py) = player_cell(p);
            if ai.want(gameai::Area::Ext(worldspace.0, px, py)) {
                roster[0].1 = ai.feet(sunny.0).unwrap().0;
                eprintln!("{}", ai.enter(&mut game, &roster, false).unwrap());
            }
            ai.step(&mut game, 1.0 / 30.0);
        }
        sneaked |= stage == 35 && game.sneaks(sunny);
        let pkg = game.extra.get(&sunny).and_then(|e| e.current_package);
        if (pkg, stage) != last {
            last = (pkg, stage);
            eprintln!("{:.1}s stage {stage}: {:?}, {:?}", game.time, pkg.map(|p| data.name(p)), ai.feet(sunny.0));
        }
        if stage >= 40 {
            break;
        }
        game.events.clear();
    }
    assert!(saw_greeting, "Sunny should explain how to approach the geckos");
    assert!(sneaked, "Sunny should use the original sneaking package after the greeting");
    assert!(game.quest(quest).objectives[&20].completed, "the original arrival script should complete the objective");
    let feet = ai.feet(sunny.0).unwrap().0;
    assert!(fnv_ai::goal::dist(feet, lookout.pos) < 128.0, "Sunny must reach the lookout: {feet:?}");

    let foe = refs.by_edid("VCG02Gecko1REF").unwrap();
    if live {
        return Some(live_fight(cooked, &mut game, &mut ai, sunny, foe, reload));
    }
    let den = refs.get(foe).unwrap();
    let pos = den.pos;
    let close = [pos[0], pos[1] + 175.0, pos[2]];
    game.set_actor_place(sunny, den.cell, close, std::f32::consts::PI)
        .unwrap();
    game.set_actor_place(foe, den.cell, pos, 0.0).unwrap();
    let people = [
        npcsense::Seen {
            id: foe.0,
            feet: pos,
            eyes: [pos[0], pos[1], pos[2] + 46.0],
            facing: [0., 1.],
            clear: true,
        },
        npcsense::Seen {
            id: sunny.0,
            feet: close,
            eyes: [close[0], close[1], close[2] + 110.0],
            facing: [0., -1.],
            clear: true,
        },
    ];
    let me = npcsense::PlayerSense {
        exterior: true,
        light: 100.,
        ..Default::default()
    };
    assert!(game.present(foe));
    assert!(game.held_weapon(sunny).is_some());
    // Controlled encounter after the original walk and objective checks. Check an obstructed
    // pair first, then bring them into clear sight. No StartCombat or damage.
    assert_eq!(game.combat_target_of(sunny), None);
    assert_eq!(game.combat_target_of(foe), None);
    let mut scan = npcsense::FightScan::default();
    for r in 0..3 {
        scan.begin(&people);
        game.begin_detection_round();
        npcsense::sense_fighters(&mut game, &me, &people, &people, &mut scan, |_, _| r > 0, |_| me.light);
        game.end_detection_hostility();
        game.call_allies();
        game.settle_awareness();
        game.end_detection_round();
        eprintln!(
            "pair {r}: gecko {:?}, Sunny {:?}",
            game.combat_target_of(foe),
            game.combat_target_of(sunny)
        );
        if r == 0 {
            assert_eq!(game.combat_target_of(foe), None);
            assert_eq!(game.combat_target_of(sunny), None);
        }
        for _ in 0..12 {
            game.tick();
        }
    }
    assert_eq!(game.combat_target_of(foe), Some(sunny));
    assert_eq!(game.combat_target_of(sunny), Some(foe));
    let before = ai.ai.agents[&sunny].activity;
    for _ in 0..3 {
        ai.hand_back(&mut game, sunny.0, close, std::f32::consts::PI);
        assert_eq!(ai.ai.agents[&sunny].activity, before);
        assert_eq!(ai.feet(sunny.0).unwrap().0, close);
        assert_eq!(game.combat_target_of(sunny), Some(foe));
    }
    assert!(!game.provocations.attacked.contains(&sunny));

    // Feed the acquired pair and the real equipped gun into the same spread and
    // cover trace as Combat::update. This checks trajectory, not the fire clock or damage.
    let (weapon, condition) = game.held_weapon(sunny).unwrap();
    let arms = nvv_game::arms::Arms::load(cooked);
    let gun = arms.guns.get(&weapon.0).unwrap_or_else(|| panic!("missing NPC gun {weapon:?}"));
    assert!(condition > 0.0 && gun.attack_clip.is_some() && gun.aim_clip.is_some());
    let muzzle = glam::Vec3::from(people[1].eyes);
    let target = glam::Vec3::from(people[0].feet);
    assert!(muzzle.distance(target) < gun.range);
    let body = nvv_game::combat::ShotBody::new(target, Some((15.0, people[0].eyes[2] - target.z)));
    let mut landed = Vec::with_capacity(32);
    for k in 1..=32 {
        let (u, v) = ((k as f32 * 0.618).fract(), (k as f32 * 0.414).fract());
        let trace = |visible| nvv_game::combat::shot_point(muzzle, body, gun.spread, u, v, &mut |_, _| visible);
        assert!(trace(false).is_none());
        if let Some(p) = trace(true) {
            assert!(p.z >= target.z && p.z <= people[0].eyes[2]);
            landed.push(p);
        }
    }
    let hits = landed.len();
    assert!(hits > 0, "no clear shot reached the gecko");
    eprintln!("weapon {weapon:?}, spread {}, range {}, {hits}/32 clear traces, 0 blocked", gun.spread, gun.range);

    // Component boundary. Feed only successful traces to the rules engine at
    // the cooked weapon's base damage. This isolates attribution, death and
    // disengagement from animation timing, armour and the full damage formula.
    let mut combat = nvv_game::combat::Combat::new();
    combat.rivals.insert(sunny.0, (0, Some(weapon.0)));
    combat.rivals.insert(foe.0, (1, None));
    let mut deaths = 0;
    for point in landed {
        if game.combat_target_of(sunny) != Some(foe) || game.is_dead(foe) {
            break;
        }
        let event = nvv_game::combat::NpcHit {
            pellets: 1,
            echo: false,
            attacker: 1, target: 0, trace: Some((muzzle, point)), weapon: Some(weapon.0),
            shot: true, raw: gun.damage, power: false,
        };
        let damage = f64::from(event.raw);
        let hit = game.hit(foe, damage, fnv_game::combat::HitInfo {
            attacker: Some(sunny), weapon: Some(weapon), location: 0,
            base_weapon_damage: damage, ..Default::default()
        });
        eprintln!("Sunny -> gecko dealt {}, remaining {}, died {}", hit.dealt, hit.health, hit.died);
        assert!(hit.dealt > 0.0);
        if let Some((victim, by, _)) = event.reaction(foe.0, sunny.0, close.into(), hit.died) {
            game.attacked_by(FormId(victim), FormId(by));
        }
        if hit.died {
            combat.release_rivals(foe.0, event.target);
            deaths += 1;
        }
        game.frames((gun.delay * 30.0).ceil().clamp(1.0, 300.0) as u64);
    }
    assert_eq!(deaths, 1);
    assert!(game.is_dead(foe));
    assert!(!combat.fighting(sunny.0) && !combat.fighting(foe.0));
    let last = game.extra[&foe].last_hit.unwrap();
    assert_eq!((last.attacker, last.weapon), (Some(sunny), Some(weapon)));
    game.settle_awareness();
    assert_ne!(game.combat_target_of(sunny), Some(foe));
    None
}

#[path = "../../../src/npcsense.rs"]
mod npcsense;
#[path = "../../../src/hitrules.rs"]
#[allow(dead_code)]
mod hitrules;
#[path = "fight/live.rs"]
mod live;
use live::live_fight;
