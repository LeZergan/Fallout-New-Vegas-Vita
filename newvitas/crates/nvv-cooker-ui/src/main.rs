// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Fallout: New Vegas Cooker, all of it in one program: the window; with `--cook` the cooker the window runs (or a
//! terminal, `--cook --help`); with `--tool` one of the tools that runs. What the window shows is what the cooker tells
//! (report.rs there): the game found, the mods, and while it cooks how far it is and how long it still takes.
//! Options given to it go on to the cooker (`--out`, `--steps`, ...).
#![windows_subsystem = "windows"]

mod cooker;
#[cfg(windows)]
mod window;

use cooker::{Cooker, Stage};
use nvv_cooker::is_game as find_game;

/// "3 min 05 s", "1 h 12 min".
fn exact(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// A guess is not said to the second.
fn about(secs: f32) -> String {
    match secs {
        s if s < 50.0 => "less than a minute".to_string(),
        s if s < 3570.0 => format!("about {} min", (s / 60.0).round().max(1.0)),
        s => {
            let m = (s / 300.0).round() as u32 * 5;
            format!("about {} h {:02} min", m / 60, m % 60)
        }
    }
}

fn size(bytes: f64) -> String {
    if bytes < 1e9 { format!("{:.0} MB", bytes / 1e6) } else { format!("{:.1} GB", bytes / 1e9) }
}

fn first_up(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// A step's name in the list, as anyone would say it.
fn plain(step: &str) -> &str {
    match step {
        "logic" | "gamesnap" => "game rules",
        "survey" => "a first look",
        "navpieces" | "navcook" => "walking paths",
        "lips" => "lip movements",
        "voices" => "voices",
        "music" | "soun" | "ambient" | "footsteps" | "levels" | "moresounds" => "sounds and music",
        "radio" => "radio",
        "objects" | "loose" | "pools" | "destruct" | "props" => "objects",
        "loot" | "arms" | "lockpick" | "lockmat" => "items",
        "weapons" | "firstperson" | "scopes" | "moreweapons" => "weapons",
        "actors" | "creator" | "idles" | "bodies" => "people",
        "creatureattacks" | "hostility" | "spawns" => "creatures",
        "gore" | "marks" | "blastfx" | "placedfx" | "impactfx" | "weatherfx" | "imads" => "effects",
        "dialogue" => "conversations",
        "world" | "places" | "air" | "lamps" | "opening" | "seams" | "imposters" => "the world",
        "texpak" | "newer" => "textures",
        "close" | "finer" => "sharper textures",
        "pipboy" | "loading" | "pictures" | "cjkfont" | "achievements" => "screens",
        "copy" => "copying to the Vita",
        other => other,
    }
}

/// What a button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Cook,
    /// The mods alone.
    Mods,
    /// The game, in the place of a finished cook of another copy.
    Anew,
    ModsFolder,
    Copy,
    Open,
    Unpack,
    Game,
    /// Another folder for the data.
    Place,
    Update,
    Stop,
    Log,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Good,
    Bad,
}

/// What the window shows: made anew several times a second, drawn when it is another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub title: String,
    pub head: String,
    pub tone: Tone,
    pub text: String,
    /// The part done, while it cooks.
    pub bar: Option<f32>,
    /// The two places, each with what is to say of it. (None: only the words above are shown.)
    pub places: Option<[(String, String); 2]>,
    pub gameos: bool,
    pub mods: Vec<(bool, String)>,
    pub note: String,
    /// The one to press next, and the others.
    pub main: Option<(Act, String)>,
    pub more: Vec<(Act, String)>,
    /// While it looks again nothing can be pressed.
    pub still: bool,
}

/// The window for how things stand.
fn view(k: &Cooker) -> View {
    let name = "Fallout: New Vegas Cooker".to_string();
    match &k.stage {
        Stage::Cooking => return cooking(k, name),
        Stage::Looking if k.unpacking => return View { title: name, head: "Unpacking the game".into(), text: k.said.clone(), main: Some((Act::Stop, "Stop".into())), ..View::default() },
        Stage::Looking if k.game.is_empty() => return View { title: name, head: "Looking for the game ...".into(), ..View::default() },
        _ => {}
    }
    let waits = k.any_mods() && k.mods_guess > 0.0;
    // The game's data is on the Vita connected and not here: mods go over that, and the game is not cooked again.
    let there = !k.ready && k.base.is_some();
    let packed = k.parts.is_some() && !k.more;
    let (head, tone, mut text) = match k.shown() {
        _ if packed => ("The game is still packed", Tone::Plain, "It is still in the files it was downloaded in. The cooker can unpack it beside them.".to_string()),
        Stage::Done { copied: true, secs } => ("Copied to the Vita", Tone::Good, format!("It took {}. Install Fallout-New-Vegas.vpk with VitaShell if you have not yet, then start the game.", exact(*secs))),
        Stage::Done { secs, .. } if k.only_mods => ("The mods are done", Tone::Good, format!("It took {}. Copy only the folder mods (it is in fnv) to the Vita, into ux0:data/fnv. The game there stays.", exact(*secs))),
        Stage::Done { secs, .. } => ("Done", Tone::Good, format!("It took {}. Copy the folder fnv to the Vita, into ux0:data.", exact(*secs))),
        Stage::Stopped => ("Stopped", Tone::Plain, "What is done is kept: it goes on from there.".to_string()),
        Stage::Failed(why) => ("It did not work", Tone::Bad, why.clone()),
        _ if k.game.is_empty() => ("Where is the game?", Tone::Plain, "Fallout: New Vegas was not found. Choose its folder, or drop it here.".to_string()),
        _ if there && waits => ("The game is on the Vita", Tone::Plain, format!("The new mods take {}. The game is not cooked again.", about(k.mods_guess))),
        _ if there && !k.begun => ("The game is on the Vita", Tone::Good, "To add mods, drop them on this window. The game is not cooked again.".to_string()),
        _ if k.ready && waits => ("The game is cooked", Tone::Plain, format!("The new mods take {}. The game stays as it is.", about(k.mods_guess))),
        _ if k.ready => ("Ready for the Vita", Tone::Good, "Copy the folder fnv to the Vita, into ux0:data. In VitaShell press SELECT to connect USB.".to_string()),
        _ if k.replaces => ("Ready to cook", Tone::Plain, format!("{}. The data there is of another copy of the game and will be replaced.", first_up(&about(k.guess)))),
        _ => ("Ready to cook", Tone::Plain, format!("{} on this PC. You can go on using it meanwhile.", first_up(&about(k.guess)))),
    };
    let mut say = |s: String| text = format!("{text}\n{s}");
    if !k.left.is_empty() {
        say(format!("Left out, because it did not cook: {}.", k.left.join(", ")));
    }
    if !k.lacks.is_empty() && !k.game.is_empty() {
        say(k.lacks.clone());
    }
    if !k.ready && !there && waits && !packed && !k.game.is_empty() {
        say("Is the game on the Vita already? Connect it (VitaShell: SELECT), and the mods are cooked alone.".to_string());
    }
    let full = k.free.zip(k.room).filter(|(free, need)| !k.ready && !(there && (waits || !k.begun)) && free < need && !k.game.is_empty());
    if let Some((free, need)) = full {
        say(format!("That drive is too full: about {} are needed and {} are free. Make room, or choose a folder on another drive.", size(need as f64), size(free as f64)));
    }
    let mut more = Vec::new();
    let main = if packed {
        k.parts.as_ref().map(|p| (Act::Unpack, format!("Unpack the game ({})", size(p.1 as f64))))
    } else if k.game.is_empty() {
        Some((Act::Game, "Choose the game's folder".to_string()))
    } else if k.adding() {
        None
    } else if (k.ready || there) && waits {
        if there {
            more.push((Act::Cook, "Cook the game".to_string()));
        }
        Some((Act::Mods, if matches!(k.shown(), Stage::Failed(_)) { "Try again" } else { "Cook the mods" }.to_string()))
    } else if there && !k.begun {
        more.push((Act::Cook, "Cook the game".to_string()));
        Some((Act::ModsFolder, "Open the mods folder".to_string()))
    } else if full.is_some() {
        more.push((Act::Cook, "Cook anyway".to_string()));
        Some((Act::Place, "Choose another folder".to_string()))
    } else if k.whole && k.replaces && !k.ready {
        more.push((Act::Place, "Choose another folder".to_string()));
        Some((Act::Anew, "Cook the game anew".to_string()))
    } else if !k.ready {
        let label = match k.shown() {
            Stage::Failed(_) => "Try again",
            Stage::Stopped => "Go on",
            _ => "Cook",
        };
        Some((Act::Cook, label.to_string()))
    } else if k.card.is_some() {
        Some((Act::Copy, "Copy to the Vita".to_string()))
    } else {
        Some((Act::Open, "Open the folder".to_string()))
    };
    let first = main.as_ref().map(|m| m.0);
    if k.ready && first != Some(Act::Copy) && k.card.is_some() {
        more.push((Act::Copy, "Copy to the Vita".to_string()));
    }
    if k.ready && first != Some(Act::Open) {
        more.push((Act::Open, "Open the folder".to_string()));
    }
    if let Some(p) = k.parts.as_ref().filter(|_| k.more) {
        more.push((Act::Unpack, format!("Unpack the rest ({})", size(p.1 as f64))));
    }
    if k.ready && k.newer > 0 {
        more.push((Act::Update, format!("Update the data ({})", about(k.newer_takes))));
    }
    if matches!(k.shown(), Stage::Failed(_)) || !k.left.is_empty() {
        more.push((Act::Log, "Show the log".to_string()));
    }
    let game = if k.game.is_empty() { (String::new(), String::new()) } else { (k.game.clone(), format!("{}, {} of {} add-ons", k.text(), k.addons.0, k.addons.1)) };
    let room = k.free.map_or(String::new(), |f| format!("{} free", size(f as f64)));
    View {
        title: name,
        head: head.to_string(),
        tone,
        text,
        bar: None,
        places: Some([game, (k.out.display().to_string(), room)]),
        gameos: k.gameos(),
        mods: k.mods.iter().map(|m| (m.0, m.1.clone())).collect(),
        note: k.note.clone(),
        main,
        more,
        still: matches!(k.stage, Stage::Looking),
    }
}

fn cooking(k: &Cooker, name: String) -> View {
    let Some(s) = &k.sample else {
        return View { title: name, head: "Getting ready ...".into(), text: k.said.clone(), bar: Some(0.0), main: Some((Act::Stop, "Stop".into())), ..View::default() };
    };
    let copying = s.now.iter().any(|n| n == "copy");
    let mut now: Vec<&str> = Vec::new();
    for n in s.now.iter().map(|n| plain(n)) {
        if !now.contains(&n) {
            now.push(n);
        }
    }
    let what = if copying {
        format!("Copying to the Vita: {} of {}", size(s.done as f64 * 1048576.0), size(s.whole as f64 * 1048576.0))
    } else if k.over_mods {
        format!("Mods: {}", k.mod_line())
    } else {
        "You can go on using the PC. What is done is kept if you stop.".to_string()
    };
    let part = (s.part * 100.0).min(99.0).floor();
    View {
        title: format!("{part}% - {name}"),
        head: format!("{part}%   {} left", about(s.left)),
        text: if copying { what } else { format!("Now: {}\n{what}", if now.is_empty() { "the last files".to_string() } else { now.join(", ") }) },
        bar: Some(s.part),
        main: Some((Act::Stop, "Stop".into())),
        ..View::default()
    }
}

/// The tools bake on every processor at once: their large blocks are kept, not asked of Windows each time.
#[global_allocator]
static MEMORY: nvv_cooker::Blocks = nvv_cooker::Blocks::new();

fn main() {
    nvv_cooker::for_meshes();
    // One of the tools, started by the cooker.
    if nvv_cooker::run_tool() {
        return;
    }
    let given: Vec<String> = std::env::args().skip(1).collect();
    if given.first().is_some_and(|a| a == "--cook") {
        #[cfg(windows)]
        window::terminal();
        return nvv_cooker::main();
    }
    #[cfg(windows)]
    window::run(Cooker::new(nvv_cooker::own_folder(), nvv_cooker::settings_dir(), given));
    #[cfg(not(windows))]
    eprintln!("The window is for Windows: --cook runs the cooker without it ({} options given).", given.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn times_are_said_as_people_say_them() {
        assert_eq!([about(20.0), about(100.0), about(761.0), about(4000.0)], ["less than a minute", "about 2 min", "about 13 min", "about 1 h 05 min"]);
        assert_eq!([exact(9.0), exact(761.0), exact(3700.0)], ["9 s", "12 min 41 s", "1 h 01 min"]);
    }

    /// There is always one thing to press next, and it is the right one.
    #[test]
    fn the_button_is_the_next_step() {
        let mut k = Cooker::new(PathBuf::from("."), PathBuf::from("nowhere"), Vec::new());
        k.stage = Stage::Ready;
        let next = |k: &Cooker| view(k).main.map(|m| m.0);
        assert_eq!(next(&k), Some(Act::Game));
        k.game = "D:\\Game\\Data".into();
        assert_eq!(next(&k), Some(Act::Cook));
        k.stage = Stage::Cooking;
        assert_eq!(next(&k), Some(Act::Stop));
        k.stage = Stage::Failed("No room.".into());
        assert_eq!((next(&k), view(&k).main.unwrap().1.as_str()), (Some(Act::Cook), "Try again"));
        assert!(view(&k).more.iter().any(|m| m.0 == Act::Log));
        (k.stage, k.ready) = (Stage::Ready, true);
        assert_eq!(next(&k), Some(Act::Open));
        k.card = Some("E:".into());
        assert_eq!(next(&k), Some(Act::Copy));
        // A new mod is cooked first; one that is cooked already needs nothing.
        k.mods = vec![(true, "Guns.7z".into(), 0)];
        k.mods_guess = 60.0;
        assert_eq!(next(&k), Some(Act::Mods));
        assert!(view(&k).more.iter().any(|m| m.0 == Act::Copy));
        k.mods_guess = 0.0;
        assert_eq!(next(&k), Some(Act::Copy));
        // The game is on the Vita alone: new mods are cooked over that, and nothing asks for the game again.
        (k.ready, k.base, k.free, k.room, k.mods_guess) = (false, Some("E:\\data\\fnv".into()), Some(1 << 30), Some(9 << 30), 60.0);
        assert_eq!(next(&k), Some(Act::Mods));
        k.mods_guess = 0.0;
        assert_eq!(next(&k), Some(Act::ModsFolder));
        k.base = None;
        // A finished cook of another copy is replaced only by its own button.
        (k.replaces, k.whole, k.free) = (true, true, Some(99 << 30));
        assert_eq!(next(&k), Some(Act::Anew));
        (k.replaces, k.whole) = (false, false);
        (k.ready, k.free, k.room) = (false, Some(1 << 30), Some(9 << 30));
        assert_eq!(next(&k), Some(Act::Place));
        k.parts = Some(("D:\\Zips".into(), 7_000_000_000));
        assert_eq!(next(&k), Some(Act::Unpack));
    }
}
