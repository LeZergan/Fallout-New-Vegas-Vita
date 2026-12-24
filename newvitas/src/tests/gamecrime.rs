//! Exercise the Vita's crime hooks on a cooked snapshot without modifying it.

use crate::gamecrime;
use fnv_game::crime::{faction_flags, Kind, Note};
use fnv_game::detection::{Band, Settings, Situation};
use fnv_game::functions::{actor_value, reputation_hide, reputation_real, reputation_store};
use fnv_sim::FormId;

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn ownership_witnesses_and_actual_reputation_changes() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.new_game();
    let player = FormId::PLAYER_REF;
    let karma = |g: &mut fnv_game::Game| actor_value(g, player, fnv_game::actor_values::KARMA).unwrap();
    let (&faction, &rep) = data.faction_reputations.iter().filter(|&(faction, rep)| {
        data.reputation_names.contains_key(rep) && data.reputations.get(rep).is_some_and(|&scale| scale > 1.0)
            && game.faction_flags(*faction) & (faction_flags::TRACK_CRIME | faction_flags::EVIL) == faction_flags::TRACK_CRIME
    }).min_by_key(|(&faction, _)| faction).expect("crime-tracking faction with a reputation");
    // FalloutNV.esm SSBottleFull, independent of the localized display name.
    let item = FormId(0x0010_3b1e);
    assert!(data.ingestibles.contains_key(&item), "missing Sunset Sarsaparilla");
    let container = refs.refs.values().find(|r| forms.sig(r.base).as_ref() == Some(b"CONT")).unwrap().base;
    let witness = refs.refs.values().find(|r| &r.sig == b"ACHR" && game.present(r.id) && !game.is_dead(r.id) && r.id != player).unwrap().id;
    let start_karma = karma(&mut game);
    let theft = game.crime_settings().stealing;
    let mut standing = gamecrime::Reputation::new(&game);

    let free = game.world.place(item, None, [0.0; 3], [0.0; 3], 1).unwrap();
    let owned = game.world.place(item, None, [0.0; 3], [0.0; 3], 1).unwrap();
    game.world.get(owned).unwrap().extra.owner = Some(faction);
    assert_eq!(gamecrime::activate(&mut game, free).unwrap()["result"], "picked_up");
    assert_eq!(karma(&mut game), start_karma);
    assert_eq!(gamecrime::activate(&mut game, owned).unwrap()["result"], "picked_up");
    assert_eq!(karma(&mut game), start_karma + theft);
    assert_eq!(reputation_real(&game, rep)[0], 0.0);

    let chest = game.world.place(container, None, [0.0; 3], [0.0; 3], 1).unwrap();
    game.world.get(chest).unwrap().extra.owner = Some(faction);
    game.world.add_item(chest, item, 2).unwrap();
    let stock = game.world.item_count(chest, item).unwrap();
    let settings = Settings::read(&game);
    let seen = game.detect(&settings, witness, player, &Situation { line_of_sight: true, in_view: true, light: 100.0, ..Default::default() }).0;
    assert_eq!(seen.band, Band::Detected);
    assert!(game.crime_witnesses().contains(&witness));
    assert_eq!(gamecrime::loot_move_at(&mut game, chest, player, item, stock, fnv_sim::Pick::ANY), stock);
    assert_eq!(gamecrime::loot_move_at(&mut game, chest, player, item, stock, fnv_sim::Pick::ANY), 0);
    assert_eq!(karma(&mut game), start_karma + theft * 2.0);
    let infamy = reputation_real(&game, rep)[0];
    assert!(infamy > 0.0);

    // A worn 10mm pistol (WeapNV10mmPistol) taken from a body keeps its condition, and only
    // the row's units move.
    let pistol = FormId(0x0000_434f);
    let body = game.world.place(container, None, [0.0; 3], [0.0; 3], 1).unwrap();
    game.world.add_item_at_condition(body, pistol, 1, Some(0.25)).unwrap();
    game.world.add_item_at_condition(body, pistol, 1, Some(0.5)).unwrap();
    assert_eq!(gamecrime::loot_move_at(&mut game, body, player, pistol, 5, fnv_sim::Pick::row(Some(0.25), 0)), 1);
    let worn: Vec<f32> = game.world.inventory_mut(player).unwrap().groups().filter(|g| g.0 == pistol).map(|g| g.1.condition_or_whole()).collect();
    assert_eq!(worn, [0.25]);
    assert_eq!(game.world.item_count(body, pistol).unwrap(), 1);

    // What is in the hand can be put away: it comes out of the hand first.
    let at = fnv_sim::Pick::row(Some(0.25), 0);
    game.world.equip_at(player, pistol, at).unwrap();
    assert_eq!(gamecrime::hand_over(&mut game, player, chest, pistol, 1, at), 1);
    assert!(!game.world.inventory_mut(player).unwrap().equipped().contains(&pistol));
    assert!(game.world.inventory_mut(chest).unwrap().groups().all(|g| !g.1.equipped));

    game.world.lock(chest, Some(0)).unwrap();
    let level = fnv_game::lockpick::Level::of(0);
    gamecrime::lock_opened(&mut game, chest, level, false);
    gamecrime::lock_opened(&mut game, chest, level, false);
    assert!(!game.world.lock_of(chest).unwrap().locked);
    assert_eq!(karma(&mut game), start_karma + theft * 3.0);
    assert!(game.crimes.take_notes().iter().any(|note| matches!(note, Note::Crime { kind: Kind::Lock, .. })));

    reputation_store(&mut game, rep, 1, 1.0);
    game.events.clear();
    let mut changes = Vec::new();
    standing.changes(&game, |id, axis, delta| changes.push((id, axis, delta)));
    assert_eq!(changes, [(rep, "infamy", infamy), (rep, "fame", 1.0)]);

    let before = game.player.reputation.clone();
    reputation_store(&mut game, rep, 1, 0.0);
    reputation_hide(&mut game, &before);
    standing.changes(&game, |_, _, _| panic!("disguise changed real reputation"));
    reputation_store(&mut game, rep, 0, 0.0);
    changes.clear();
    standing.changes(&game, |id, axis, delta| changes.push((id, axis, delta)));
    assert_eq!(changes, [(rep, "infamy", -infamy)]);

    let saved = game.snapshot();
    let world = fnv_sim::World::restore(&forms, &refs, &saved.sim).unwrap();
    let mut loaded = fnv_game::Game::restore(&data, world, Default::default(), &saved).unwrap();
    assert_eq!(karma(&mut loaded), start_karma + theft * 3.0);
    assert_eq!(reputation_real(&loaded, rep), [0.0, 1.0]);
    gamecrime::Reputation::new(&loaded).changes(&loaded, |_, _, _| panic!("loading produced a reputation notice"));
}

/// The Platinum Chip taken from Benny's body (its OnAdd: `setstage VMQTops 80`, and Vulpes
/// comes to the Strip), as with every scripted item from a body or a container.
#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn a_cloak_spell_hides_its_target() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);
    let s: State = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let s: &'static State = Box::leak(Box::new(s));
    let mut g = fnv_game::Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
    g.new_game();
    let boone = s.1.by_edid("CraigBooneREF").unwrap();
    // Abilities work on those about the player only.
    g.run_console_line("player.moveto CraigBooneREF", Default::default()).unwrap();
    let mut chameleon = |line: &str| {
        g.run_console_line(line, Default::default()).unwrap();
        (0..10).for_each(|_| { g.tick(); });
        let cell = g.cell_of(boone).unwrap();
        g.loaded_cells.insert(cell);
        g.actor_value_now(boone, fnv_game::detection::CHAMELEON)
    };
    // How every nightkin, Lily and the nightstalkers hide (CrNightkinSCRIPT).
    assert_eq!(chameleon("CraigBooneREF.addspell StealthBoyInvisibilitySpell"), 95.0);
    assert_eq!(chameleon("CraigBooneREF.removespell StealthBoyInvisibilitySpell"), 0.0);
    chameleon("CraigBooneREF.additem StealthBoy 1");
    assert_eq!(chameleon("CraigBooneREF.equipitem StealthBoy"), 75.0);
}

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn the_chip_taken_from_benny_moves_the_story() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let mut game = fnv_game::Game::new(&data, fnv_sim::World::new(&forms, &refs, Default::default()), Default::default());
    game.new_game();
    let form = |e: &str| forms.by_edid(e).unwrap_or_else(|| panic!("{e}"));
    let named = |e: &str| refs.by_edid(e).unwrap_or_else(|| panic!("{e}"));
    let (benny, vulpes, chip) = (named("BennyREF"), named("VVulpesIncultaStripRef"), form("VPlatinumChip"));
    assert!(!game.present(vulpes));
    game.world.add_item(benny, chip, 1).unwrap();
    assert_eq!(gamecrime::loot_move_at(&mut game, benny, FormId::PLAYER_REF, chip, 1, fnv_sim::Pick::ANY), 1);
    assert!(game.present(vulpes), "the chip's OnAdd did not run");
}

/// The lines a sample of the game's actors say about the player for the topics a fight and
/// a meeting ask, with the random picks among them: which they are, and how long the choice
/// takes. The digest is of the picks, so a faster choice must give the same one.
#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn the_lines_actors_choose() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);
    let s: State = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let s: &'static State = Box::leak(Box::new(s));
    let mut g = fnv_game::Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
    g.new_game();
    let topics: Vec<_> = ["NormalToAlert", "NormalToCombat", "AlertToCombat", "CombatToNormal", "Attack", "Hit", "Death", "AlertIdle", "HELLO", "GREETING", "GOODBYE", "Assault"]
        .iter()
        .filter_map(|t| g.data.by_edid(t))
        .collect();
    let mut actors: Vec<_> = s.1.refs.iter().filter(|(_, p)| g.data.actors.contains_key(&p.base)).map(|(r, _)| *r).collect();
    actors.sort();
    let actors: Vec<_> = actors.into_iter().step_by(23).collect();
    let made = std::time::Instant::now();
    println!("{} topics made ready in {:?}", g.prepare_lines(), made.elapsed());
    let mut slowest = (0, 0, 0);
    let (mut digest, mut said, mut silent, mut silent_us) = (0xcbf29ce484222325u64, 0, 0, 0u128);
    let start = std::time::Instant::now();
    for &a in &actors {
        for &t in &topics {
            let at = std::time::Instant::now();
            let line = g.select_line(a, Some(fnv_sim::FormId::PLAYER_REF), t);
            slowest = slowest.max((at.elapsed().as_micros(), a.0, t.0));
            match line {
                Some(_) => said += 1,
                None => {
                    silent += 1;
                    silent_us += at.elapsed().as_micros();
                }
            }
            digest = (digest ^ u64::from(line.map_or(0, |l| l.0))).wrapping_mul(0x100000001b3);
        }
    }
    println!("{} actors, {} topics: {said} lines, {silent} without; digest {digest:016x}; {:?} in all, {silent_us} us on the silent", actors.len(), topics.len(), start.elapsed());
    println!("the slowest: {} us, {:08X} for {:08X}", slowest.0, slowest.1, slowest.2);
    // The topics offered in a conversation: every top-level one is asked of who is spoken to.
    let (top, mut first, mut offered) = (g.data.top_level.clone(), Vec::new(), 0xcbf29ce484222325u64);
    for &a in actors.iter().step_by(9) {
        let at = std::time::Instant::now();
        for &t in &top {
            let line = g.select_line(a, Some(fnv_sim::FormId::PLAYER_REF), t);
            offered = (offered ^ u64::from(line.map_or(0, |l| l.0))).wrapping_mul(0x100000001b3);
        }
        first.push(at.elapsed().as_micros());
    }
    first.sort_unstable();
    println!("{} topics offered to {} people: {} us half the time, {} at most; digest {offered:016x}", top.len(), first.len(), first[first.len() / 2], first[first.len() - 1]);
    let again = std::time::Instant::now();
    for &a in &actors[..40] {
        for &t in &topics {
            g.select_line(a, Some(fnv_sim::FormId::PLAYER_REF), t);
        }
    }
    println!("40 actors asked again: {:?}", again.elapsed());
    assert!(said > 100 && silent > 100);
}
