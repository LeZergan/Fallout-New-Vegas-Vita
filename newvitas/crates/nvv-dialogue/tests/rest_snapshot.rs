//! Time passing (`src/gamerest.rs`) on a locally cooked snapshot (read only).

#[path = "../../../src/gamerest.rs"]
mod gamerest;

use fnv_game::actor_values::HEALTH;
use fnv_game::Game;
use fnv_sim::FormId;

const PLAYER: FormId = FormId::PLAYER_REF;

fn hurt(g: &mut Game) -> f64 {
    g.restore_health(PLAYER);
    g.hit(PLAYER, 20.0, Default::default());
    let (now, most) = g.health_of(PLAYER);
    assert!(now < most, "the player is hurt");
    now
}

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn hours_pass_for_the_calendar_and_the_body() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = Game::new(&data, world, Default::default());
    game.new_game();
    let g = &mut game;

    // Play over midnight, frame by frame: the day, the days passed and the hour go on.
    let (id, _) = forms.global_by_edid(fnv_sim::clock::GAME_HOUR).unwrap();
    g.world.set_global(id, 23.99).unwrap();
    let before = g.world.calendar().unwrap();
    let mut hour = before.hour;
    for _ in 0..30 * 60 * 2 {
        hour = gamerest::run_clock(g, 30.0 / 3600.0 / 30.0).unwrap();
    }
    let after = g.world.calendar().unwrap();
    assert_eq!(hour, after.hour);
    assert!((after.hour - 0.99).abs() < 0.01, "{after:?}");
    assert_ne!(after.day, before.day);
    assert!((after.days_passed - before.days_passed - 1.0 / 24.0).abs() < 0.001, "{before:?} {after:?}");

    // A wait restores nothing by itself; a sleep only as its last hour passes.
    assert!(!g.hardcore());
    let low = hurt(g);
    gamerest::pass_hour(g, false, true).unwrap();
    assert_eq!(g.health_of(PLAYER).0, low, "a wait");
    gamerest::pass_hour(g, true, false).unwrap();
    assert_eq!(g.health_of(PLAYER).0, low, "a sleep not over");
    gamerest::pass_hour(g, true, true).unwrap();
    let (now, most) = g.health_of(PLAYER);
    assert_eq!(now, most, "a sleep slept out");

    // Hardcore: the needs rise with a trip's hours, and a sleep heals nothing.
    g.player.hardcore = Some(true);
    assert!(g.hardcore());
    let thirst = fnv_game::functions::actor_value(g, PLAYER, fnv_game::aid::DEHYDRATION).unwrap();
    let days = g.world.calendar().unwrap().days_passed;
    let c = gamerest::pass_trip(g, 5.0).unwrap();
    assert!((c.days_passed - days - 5.0 / 24.0).abs() < 0.001);
    let later = fnv_game::functions::actor_value(g, PLAYER, fnv_game::aid::DEHYDRATION).unwrap();
    println!("dehydration {thirst} -> {later} over 5 hours");
    assert!(later > thirst);
    let low = hurt(g);
    gamerest::pass_hour(g, true, true).unwrap();
    assert!(g.health_of(PLAYER).0 < g.health_of(PLAYER).1 && g.health_of(PLAYER).0 <= low + 1.0);
}

/// The Well Rested beds (SCPT 000B5431): the script must hear of the bed as the Sleep menu
/// opens, see the player asleep in it, and casts the spell back in play (`GameLayer::bed_told`).
#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn a_night_in_a_hotel_bed_leaves_the_player_well_rested() {
    use fnv_game::game::{menus, ActMode};
    const BED: FormId = FormId(0x146CB3);
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let perk = data.by_edid("WellRestedPerk").expect("the perk");
    let night = |told: bool| {
        let world = fnv_sim::World::new(&forms, &refs, Default::default());
        let mut game = Game::new(&data, world, Default::default());
        game.new_game();
        let g = &mut game;
        g.loaded_cells.insert(FormId(0x146BE4));
        g.tick();
        g.open_menu(menus::SLEEP_WAIT);
        if told {
            g.activate(PLAYER, BED, ActMode::Hand).unwrap();
        }
        g.rest.begin(true, 1);
        g.tick();
        gamerest::pass_hour(g, true, true).unwrap();
        g.tick();
        g.rest.end();
        g.close_menu();
        for _ in 0..30 {
            g.tick();
        }
        g.player.perks.contains_key(&perk)
    };
    assert!(!night(false));
    assert!(night(true));
}
