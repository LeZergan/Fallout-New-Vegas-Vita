//! Finding the map's places (`src/gameplaces.rs`) on a locally cooked snapshot (read only).

#[path = "../../../src/gameplaces.rs"]
mod gameplaces;

use fnv_game::Game;
use fnv_sim::FormId;

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn places_have_their_own_reach_and_give_experience_once() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = Game::new(&data, world, Default::default());
    game.new_game();
    let g = &mut game;

    let mut radii = std::collections::BTreeMap::<i32, u32>::new();
    let (mut own, mut off) = (0, 0);
    for m in refs.refs.values().filter(|r| r.map_marker.is_some()) {
        own += u32::from(m.radius.is_some_and(|r| r > 0.0));
        match gameplaces::reach(g, m.id) {
            Some(r) => *radii.entry(r as i32).or_default() += 1,
            None => off += 1,
        }
    }
    println!("{own} markers with a radius of their own, {off} switched off; by reach: {radii:?}");
    assert!(radii.len() > 1, "the records' own radii");

    // Goodsprings' marker.
    let marker = FormId(0x000C_DF51);
    assert_eq!(gameplaces::reach(g, marker), refs.get(marker).unwrap().radius);
    let xp = g.player.xp;
    let gained = gameplaces::found(g, marker).expect("found now");
    assert!(gained > 0);
    assert_eq!(g.player.xp, xp + gained as f64);
    assert_eq!(gameplaces::found(g, marker), None, "once");
    assert_eq!(g.player.xp, xp + gained as f64);
}
