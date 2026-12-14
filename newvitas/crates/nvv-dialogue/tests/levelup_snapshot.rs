//! The level-up menu (`src/gamelevelup.rs`): its words, and on a locally cooked snapshot
//! (read only) its skill points, perks and what they leave in the game and its save.

#[path = "../../../src/gamelevelup.rs"]
mod gamelevelup;
#[path = "../../../src/gamewords.rs"]
mod gamewords;

use fnv_game::functions::actor_value;
use fnv_game::game::menus;
use fnv_game::Game;
use fnv_sim::FormId;
use gamelevelup::LevelUp;

fn perk(g: &Game, edid: &str) -> FormId {
    let id = g.data.by_edid(edid).unwrap_or_else(|| panic!("no perk {edid}"));
    assert!(g.data.perks.contains_key(&id), "{edid} is no perk");
    id
}

/// Every point into the skill of code `skill`, what is left wherever it fits.
fn spend(lu: &mut LevelUp, skill: u16) {
    let row = lu.skills.skills.iter().position(|&s| s == skill).unwrap();
    while lu.skills.raise(row) {}
    for i in 0..lu.skills.skills.len() {
        while lu.skills.raise(i) {}
    }
    assert!(lu.complete());
}

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn points_and_perks_are_given_and_kept() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = Game::new(&data, world, Default::default());
    game.new_game();
    let g = &mut game;
    g.menu = None;
    let player = FormId::PLAYER_REF;
    use fnv_game::actor_values::{INTELLIGENCE, GUNS as GUNS_AV};

    // Level 2: the points of Intelligence, an incomplete page that does not go on, a perk
    // taken that opens the attributes page (Intense Training).
    let int = actor_value(g, player, INTELLIGENCE).unwrap().round() as i32;
    let mut lu = LevelUp::begin(g);
    println!("{} | {} | {} {}", lu.words.title, lu.counter(), lu.next_word(), lu.words.done);
    assert_eq!((lu.level, g.menu), (2, Some(menus::LEVEL_UP)));
    assert_eq!(lu.skills.points, fnv_game::levelup::skill_points(int, 2));
    assert!(lu.brings_perk() && !lu.complete() && !lu.next(g) && !lu.on_perks);
    let guns = actor_value(g, player, GUNS_AV).unwrap();
    spend(&mut lu, GUNS_AV);
    assert!(!lu.next(g) && lu.on_perks);
    println!("{}\n{}", lu.counter(), lu.perk_rows[0].info);
    assert!(lu.perk_rows.iter().all(|p| !p.info.lines().next().unwrap().ends_with(',')), "no comma left over");
    assert_eq!(actor_value(g, player, GUNS_AV).unwrap(), guns + f64::from(lu.skills.points), "the perks see the points given");
    lu.back(g);
    assert_eq!(actor_value(g, player, GUNS_AV).unwrap(), guns, "Back takes them out");
    assert!(!lu.next(g) && lu.on_perks);
    let intense = perk(g, "IntenseTraining");
    lu.sel = lu.perks.as_ref().unwrap().perks.iter().position(|&p| p == intense).expect("Intense Training is offered at level 2");
    assert!(lu.toggle_perk() && lu.complete() && lu.next(g));
    println!("{}", lu.finish(g));
    assert_eq!(g.player.perks.get(&intense), Some(&1));
    assert_eq!(g.menu, Some(menus::TAG_SKILLS), "Intense Training's attributes page stays open");
    assert!(g.ui.special.is_some(), "with its point");
    let mut special = fnv_game::chargen::SpecialSheet::for_menu(g);
    assert_eq!(special.remaining(), 1);
    let strength = special.values[0];
    assert!(special.raise(0));
    special.apply(g);
    g.close_menu();
    assert_eq!(g.menu, None);

    // Level 3: no perk, the skills page is the last.
    let mut lu = LevelUp::begin(g);
    assert_eq!(lu.level, 3);
    assert!(!lu.brings_perk());
    assert_eq!(lu.next_word(), lu.words.done);
    spend(&mut lu, GUNS_AV);
    assert!(lu.next(g));
    lu.finish(g);
    assert_eq!(g.menu, None);

    // A perk asking for a skill the points of this very level reach.
    let wants = |g: &Game, id: &FormId| {
        let p = g.perk_def(*id).unwrap();
        p.playable && !p.hidden && !p.is_trait && p.min_level > 0 && p.min_level <= 4
    };
    let mut before: Vec<FormId> = data.perks.keys().copied().filter(|id| wants(g, id)).collect();
    before.retain(|id| !fnv_game::chargen::requirements_met(g, *id));
    let mut seen = false;
    for skill in fnv_game::levelup::menu_skills(g) {
        let mut lu = LevelUp::begin(g);
        if lu.level > 4 {
            g.player.level = Some(3);
            g.sync_player_level();
            g.close_menu();
            lu = LevelUp::begin(g);
        }
        // Just under the first requirement this level's points can pass.
        let base = g.player.skill_points.clone();
        spend(&mut lu, skill);
        lu.next(g);
        let p = lu.perks.as_ref().unwrap();
        seen |= p.perks.iter().zip(&p.available).any(|(id, ok)| *ok && before.contains(id));
        lu.back(g);
        assert_eq!(g.player.skill_points, base);
    }
    println!("a perk opened by this level's own points: {seen}");
    g.close_menu();

    // Kept in the save.
    let text = serde_json::to_vec(&g.snapshot()).unwrap();
    let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&text).unwrap();
    let world = fnv_sim::World::restore(&forms, &refs, &snap.sim).unwrap();
    let mut back = Game::restore(&data, world, Default::default(), &snap).unwrap();
    assert_eq!(back.player.skill_points, g.player.skill_points);
    assert_eq!(back.player.perks, g.player.perks);
    assert_eq!(back.player_level(), g.player_level());
    assert_eq!(fnv_game::chargen::SpecialSheet::of_player(&mut back).values[0], strength + 1);
}
