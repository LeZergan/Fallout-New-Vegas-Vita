//! What one hit on the player costs, part by part (a measurement on the cooked game, not a
//! check): `NVV_COOKED=<cooked> cargo test -p newvitas hit_cost -- --ignored --nocapture`.

use super::*;
use std::time::Instant;

#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game"]
fn what_a_hit_on_the_player_costs() {
    let cooked = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);
    let s: State = fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let s: &'static State = Box::leak(Box::new(s));
    let (cd, _) = CombatData::load(&cooked.join("combat")).unwrap();
    let mut g = Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
    g.new_game();
    let goon = s.1.by_edid("TopsBodyguardGoon4REF").expect("the goon");
    let gun = cd.forms.weapons.iter().filter(|(_, w)| w.projectile_count > 1).map(|(id, _)| *id).min().expect("a shotgun");
    let me = FormId::PLAYER_REF;
    const N: u32 = 200;
    macro_rules! time {
        ($name:expr, $e:expr) => {{
            let t = Instant::now();
            for _ in 0..N {
                std::hint::black_box($e);
            }
            eprintln!("{:<14} {:8.1} us", $name, t.elapsed().as_secs_f64() * 1e6 / f64::from(N));
        }};
    }
    let w = cd.forms.weapons[&gun].clone();
    time!("effects", shot_effects(&cd.forms, &mut g, goon, gun, None));
    time!("attacker", attacker(&mut g, &cd.rules, goon, &w, false, false));
    time!("perks", hit_perks(&mut g, goon, gun, me));
    time!("armour", target_armor(&mut g, &cd.forms, me));
    time!("part", part_info(&cd, &g, me, "Torso"));
    time!("wear", wear_player_armor(&cd.forms, &mut g, 0.01, false));
    time!("hit", g.hit(me, 0.001, fnv_game::combat::HitInfo { attacker: Some(goon), weapon: Some(gun), ..Default::default() }));
    time!("hit, quiet", g.hit_without_lines(me, 0.001, fnv_game::combat::HitInfo { attacker: Some(goon), weapon: Some(gun), ..Default::default() }));
    for (who, about, topic) in [(me, goon, "Hit"), (goon, me, "WeaponIneffective"), (me, goon, "ArmorIneffective")] {
        time!(topic, g.combat_line(who, Some(about), topic));
    }
    time!("armour lines", g.armour_lines(Some(goon), me, 10.0, 9.0, 2.0, 0.2));
    let hit = Hit { attacker: goon.0, weapon: gun.0, mods: 0, ammo: None, target: me.0, part: "Torso", part_mult: 1.0, projectiles: 7, sneak: false, in_vats: false, roll: 0.5, unaware: false, scale: 0.0001, blocking: false, from_front: false, is_power: false };
    time!("lines: package", g.package_allows(me, 1));
    time!("lines: reaction", g.reaction_to(me, goon));
    let mut by = None;
    time!("next pellet", volley_hit(&cd, &mut g, &hit, &mut by, &mut |_| {}));
    time!("whole", weapon_hit(&cd, &mut g, &hit, &mut |_| {}));
    // The player's own shot at somebody.
    use fnv_game::actor_values as avs;
    for (name, who, code) in [("av: my skill", me, avs::UNARMED), ("av: my luck", me, avs::LUCK), ("av: my arm", me, fnv_game::combat::LEFT_ARM), ("av: its skill", goon, avs::UNARMED), ("av: its luck", goon, avs::LUCK), ("av: its arm", goon, fnv_game::combat::LEFT_ARM), ("av: its crit", goon, avs::CRITICAL_CHANCE), ("av: its melee", goon, avs::MELEE_DAMAGE), ("av: its DT", goon, 76), ("av: its health", goon, avs::HEALTH)] {
        time!(name, g.actor_value_now(who, code));
    }
    time!("my attacker", attacker(&mut g, &cd.rules, me, &w, false, false));
    time!("my perks", hit_perks(&mut g, me, gun, goon));
    time!("its armour", target_armor(&mut g, &cd.forms, goon));
    let mine = Hit { attacker: me.0, target: goon.0, ..hit };
    time!("my hit", g.hit(goon, 0.0001, fnv_game::combat::HitInfo { attacker: Some(me), weapon: Some(gun), ..Default::default() }));
    let mut by = None;
    time!("my next pellet", volley_hit(&cd, &mut g, &mine, &mut by, &mut |_| {}));
    time!("my whole", weapon_hit(&cd, &mut g, &mine, &mut |_| {}));
}

/// Pellets that share the shooter's side do to the last bit what as many whole hits do.
#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game"]
fn pellets_that_share_the_shooter_hit_as_whole_ones() {
    let cooked = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);
    let s: State = fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let s: &'static State = Box::leak(Box::new(s));
    let (cd, _) = CombatData::load(&cooked.join("combat")).unwrap();
    let goon = s.1.by_edid("TopsBodyguardGoon4REF").expect("the goon");
    let mut guns: Vec<FormId> = cd.forms.weapons.iter().filter(|(_, w)| w.projectile_count > 1).map(|(id, _)| *id).collect();
    guns.sort();
    assert!(guns.len() > 5);
    for &gun in &guns {
        for (from, to) in [(FormId::PLAYER_REF, goon), (goon, FormId::PLAYER_REF)] {
            for sneak in [false, true] {
                let volley = |shared: bool| {
                    let mut g = Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
                    g.new_game();
                    let mut by = None;
                    (0..9u8).filter_map(|n| {
                        let hit = Hit { attacker: from.0, weapon: gun.0, mods: 0, ammo: None, target: to.0, part: "Torso", part_mult: 1.0, projectiles: 9, sneak, in_vats: false, roll: f32::from(n) / 9.0, unaware: sneak, scale: 1.0, blocking: false, from_front: false, is_power: false };
                        let d = if shared { volley_hit(&cd, &mut g, &hit, &mut by, &mut |_| {}) } else { weapon_hit(&cd, &mut g, &hit, &mut |_| {}) }?;
                        Some((d.view.dealt.to_bits(), d.view.health.to_bits(), d.view.critical, d.view.died, d.view.crippled, d.crippled_arm))
                    }).collect::<Vec<_>>()
                };
                let whole = volley(false);
                assert!(!whole.is_empty());
                assert_eq!(volley(true), whole, "{gun:?} from {from:?}, sneaking {sneak}");
            }
        }
    }
}
