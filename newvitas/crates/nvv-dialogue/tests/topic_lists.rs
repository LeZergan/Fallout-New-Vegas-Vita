// SPDX-License-Identifier: GPL-3.0-or-later
//! The player's topic lists over the cooked game: what each actor offers, and how long the
//! slowest frame of the conversation takes.
use fnv_sim::FormId;

/// Every actor with a greeting among `names`: its first list, as text, and the slowest tick.
fn lists(names: &[&str]) -> Vec<(String, String)> {
    let cooked = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        nvv_gamedata::read_game(cooked.join("game.snap").as_ref()).unwrap();
    let (forms, refs, data) = (Box::leak(Box::new(forms)), Box::leak(Box::new(refs)), Box::leak(Box::new(data)));
    names.iter().map(|name| {
        let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
        let mut game = fnv_game::Game::new(data, fnv_sim::World::new(forms, refs, Default::default()), cfg);
        game.new_game();
        game.set_stage(data.by_edid("VCG01").unwrap(), 200);
        let actor = refs.by_edid(name).unwrap_or_else(|| panic!("{name}"));
        let at = refs.get(actor).unwrap();
        game.set_actor_place(FormId::PLAYER_REF, at.cell, at.pos, 0.0).unwrap();
        game.player_entered(at.cell);
        game.close_all_menus();
        let t = std::time::Instant::now();
        let started = game.start_dialogue(actor, None);
        let start = t.elapsed();
        let mut worst = std::time::Duration::ZERO;
        for _ in 0..3000 {
            if !game.dialogue_choices().is_empty() || game.dialogue.is_none() {
                break;
            }
            let t = std::time::Instant::now();
            game.tick();
            worst = worst.max(t.elapsed());
        }
        let list: Vec<String> = game.dialogue_choices().iter().map(|c| format!("{}:{} {} {:?}", c.topic, c.info, c.goodbye, c.challenge)).collect();
        eprintln!("{name}: start {start:?}, worst tick {worst:?}, {} choices", list.len());
        (name.to_string(), format!("{started:?} | {}", list.join(" | ")))
    }).collect()
}

#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game"]
fn topic_lists_of_goodsprings() {
    for (name, list) in lists(&["SunnyRef", "TrudyRef", "EasyPeteRef", "DocMitchellREF", "GSChetREF"]) {
        println!("LIST {name}: {list}");
    }
}

/// The steps of a greeting apart, over the real game: which one is slow.
#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game"]
fn greeting_steps() {
    let cooked = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        nvv_gamedata::read_game(cooked.join("game.snap").as_ref()).unwrap();
    let mut game = fnv_game::Game::new(&data, fnv_sim::World::new(&forms, &refs, Default::default()), Default::default());
    game.new_game();
    let pete = refs.by_edid("EasyPeteRef").unwrap();
    for topic in [data.greeting.unwrap(), data.goodbye.unwrap()] {
        let t = std::time::Instant::now();
        let lines = data.lines_tried(topic);
        let sort = t.elapsed();
        let t = std::time::Instant::now();
        let sayable = lines.iter().filter(|&&i| game.can_say(pete, Some(FormId::PLAYER_REF), i)).count();
        let ask = t.elapsed();
        let t = std::time::Instant::now();
        let line = game.select_line(pete, Some(FormId::PLAYER_REF), topic);
        eprintln!("{topic}: {} lines, sorted in {sort:?}, {sayable} sayable asked in {ask:?}, selected {line:?} in {:?}", lines.len(), t.elapsed());
    }
    // The list after a line with no choices of its own: every top-level topic.
    let top = game.dialogue_view().top_level().to_vec();
    let mut slow: Vec<(std::time::Duration, FormId, usize)> = top.iter().map(|&topic| {
        let t = std::time::Instant::now();
        game.select_line(pete, Some(FormId::PLAYER_REF), topic);
        (t.elapsed(), topic, data.lines_tried(topic).len())
    }).collect();
    slow.sort();
    let all: std::time::Duration = slow.iter().map(|s| s.0).sum();
    let lines: usize = slow.iter().map(|s| s.2).sum();
    eprintln!("{} top-level topics, {lines} lines, apart {all:?}; slowest {:?}", top.len(), &slow[slow.len().saturating_sub(5)..]);
    let plain = data.infos.values().find(|d| d.choices.is_empty()).unwrap();
    let t = std::time::Instant::now();
    let list = game.build_choices(pete, data.greeting.unwrap(), plain);
    eprintln!("the list of {}: {:?}", list.len(), t.elapsed());
    let t = std::time::Instant::now();
    for _ in 0..100 { game.player_dim(); }
    eprintln!("100 player_dim {:?}", t.elapsed());
}

/// A greeting looked for in the smallest steps is the one found at once, for people of every kind.
#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game"]
fn greetings_found_in_steps_are_those_found_at_once() {
    let cooked = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        nvv_gamedata::read_game(cooked.join("game.snap").as_ref()).unwrap();
    let (mut found, mut steps, mut longest) = (0, 0usize, std::time::Duration::ZERO);
    let names = ["SunnyRef", "TrudyRef", "EasyPeteRef", "DocMitchellREF", "GSChetREF", "VStreetBot01REF", "VStreetTravelerCREF", "MarcusRef", "GoodspringsSettler01Ref", "RingoRef"];
    let people: Vec<_> = names.iter().filter_map(|n| refs.by_edid(n)).collect();
    assert!(people.len() >= 8, "{} of {}", people.len(), names.len());
    for who in people {
        let game = || {
            let mut g = fnv_game::Game::new(&data, fnv_sim::World::new(&forms, &refs, Default::default()), Default::default());
            g.new_game();
            g
        };
        let whole = game().has_greeting(who);
        let (mut g, mut scan) = (game(), Default::default());
        let stepped = loop {
            let t = std::time::Instant::now();
            let r = g.greeting_step(&mut scan, who, || false);
            // (The first gathers the topic's lines, which the game does while it loads.)
            if steps > 0 { longest = longest.max(t.elapsed()); }
            steps += 1;
            if let Some(r) = r { break r; }
        };
        assert_eq!(whole, stepped, "{who}");
        found += stepped as u32;
    }
    eprintln!("{found} greet, {steps} steps, the longest {longest:?}");
}
