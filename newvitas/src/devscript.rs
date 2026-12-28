// SPDX-License-Identifier: GPL-3.0-or-later
//! A scripted run for testing (feature `devscript`, not in a player's build): the lines of
//! `ux0:data/fnv/script.txt`, one after the other, work the controls, move the player
//! and keep pictures of the game's own framebuffer.
//!
//! ```text
//! bench-saves             redirect writes to bench-saves/ for this run
//! bench-play              the same, and the menu lists and continues those saves
//! save                    an autosave
//! again [menu]            the newest save loaded, or back to the main menu
//! wait 2                  seconds
//! wait-menu               until the main menu takes its input
//! wait-play               until the world is shown and the controls work (300 s at most)
//! press cross [seconds]   a button (0.1 s unless told), several joined with +
//! stick lx ly rx ry secs  the sticks, 0..255
//! go <world hex> x y z degrees          / in <interior hex> x y z degrees
//! arena                   into the masters' test room HDCombatTest (no real world around)
//! near <REF> distance    the player that far from a placed actor, facing it (hex or Editor ID)
//! den                     the Goodsprings gecko den in the world
//! testmap                 the test room (no world) with the debug panel on
//! cast                    Sunny, Cheyenne and two den geckos into the test room
//! hour h                  the time of day
//! give <item hex>         one of it for the player (the Pip-Boy: 00015038)
//! fit <WEAP> n             the mod of its slot n (1..3) given and put on
//! wares <REF>             what a merchant sells, in the log
//! term | lock | use <REF hex>  opens a terminal, a lock, or activates
//! free                    the controls a quest took, given back
//! walk <REF> [far] [secs]  to the reference on foot along the navmesh, through load doors
//! follow <REF> <QUEST> n [secs]  keeps near the reference until the quest is at stage n
//! talk-through [secs] [n]  the conversation gone through: every line, the first new choice
//! fight [secs] [far]      aims and fires at what fights the player until none is left
//! until-stage <QUEST> n [secs]   until the quest has reached stage n
//! route <name>            a quest route's actions, talk by talk (`crate::devroute`; route/<name>.json)
//! until-menu <code|0> [secs]     until the game has that menu open (0: none)
//! state                   the player's place and the quests' objectives in the log
//! shot name               ux0:data/fnv/shots/name.tga
//! hear name [secs]        what is played, ux0:data/fnv/shots/name.wav (one side, 48 kHz)
//! glow x | imod <IMAD>    the glow's strength; an image space modifier put on
//! say words               a line in the log
//! quit
//! ```

use crate::{config, info, sys, warn, world::World};
use std::io::Write;

pub static BENCH_SAVES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this run reads its saves from bench-saves too (the script's first line).
pub fn bench_play() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::fs::read_to_string(format!("{}/script.txt", config::DATA_DIR)).is_ok_and(|t| t.trim_start().starts_with("bench-play")))
}

pub struct Script {
    lines: std::collections::VecDeque<Vec<String>>,
    /// Seconds the line under way has run.
    t: f32,
    /// The picture wanted, and the frames still to read before the one kept: Vita3K copies
    /// a surface back to the Vita's memory only once a program has been seen reading it.
    shot: Option<(String, u32)>,
    /// Reads of this shot that came back all black so far.
    black: u32,
    /// The game's time against the clock's (`pace 8`), for what is long to wait for.
    pub pace: f32,
    /// `real-time`: a route's waits and walks are not hurried, for what is measured on the way.
    real_time: bool,
    /// Sticks held across the lines after (`hold lx ly rx ry`; `hold` alone lets go): moving
    /// while pictures are taken.
    hold: Option<(u8, u8, u8, u8)>,
    /// The buttons kept down with it (`hold 128 128 128 128 l`).
    hold_buttons: u32,
    /// Seconds since the last press of a line that presses in turn, and since its business
    /// was last on.
    beat: f32,
    quiet: f32,
    /// The quest route under way (`route <name>`).
    route: Option<crate::devroute::Route>,
}

/// A form by its ID in hex or its Editor ID.
fn form(w: &World, name: Option<&String>) -> Option<u32> {
    let name = name?;
    let id = w.dev_form(name).or_else(|| u32::from_str_radix(name, 16).ok());
    if id.is_none() {
        warn!("Script: no form {name}");
    }
    id
}

/// Whether a line has run out of its time (said in the log: a test that fails there).
fn late(t: f32, most: f32, words: &[String]) -> bool {
    if t > most {
        warn!("Script: TIMEOUT after {most:.0} s: {}", words.join(" "));
    }
    t > most
}

/// A `rear` line's tap on the rear pad (V.A.T.S.), for the main loop.
pub static REAR_TAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn button(name: &str) -> u32 {
    name.split('+')
        .map(|b| match b {
            "select" => 0x1,
            "start" => 0x8,
            "up" => 0x10,
            "right" => 0x20,
            "down" => 0x40,
            "left" => 0x80,
            "l" => 0x100,
            "r" => 0x200,
            "triangle" => 0x1000,
            "circle" => 0x2000,
            "cross" => 0x4000,
            "square" => 0x8000,
            _ => {
                warn!("Script: no button {b}");
                0
            }
        })
        .fold(0, |a, b| a | b)
}

impl Script {
    pub fn read() -> Option<Self> {
        let text = std::fs::read_to_string(format!("{}/script.txt", config::DATA_DIR)).ok()?;
        let lines: std::collections::VecDeque<_> =
            text.lines().map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>()).filter(|w| w.first().is_some_and(|w| !w.starts_with('#'))).collect();
        if lines.front().is_some_and(|words| words[0] == "bench-saves" || words[0] == "bench-play") {
            BENCH_SAVES.store(true, std::sync::atomic::Ordering::Relaxed);
            info!("Script: writes isolated in bench-saves");
        }
        info!("Script: {} lines", lines.len());
        Some(Self { lines, t: 0.0, shot: None, black: 0, pace: 1.0, real_time: false, hold: None, hold_buttons: 0, beat: 0.0, quiet: 0.0, route: None })
    }

    /// One frame: what the pad holds now. False: the script ends the run.
    pub fn step(&mut self, pad: &mut sys::SceCtrlData, mut world: Option<&mut World>, dt: f32) -> bool {
        self.t += dt;
        pad.buttons |= self.hold_buttons;
        if let Some(h) = self.hold {
            (pad.lx, pad.ly, pad.rx, pad.ry) = h;
        }
        let Some(words) = self.lines.front().cloned() else { return true };
        let num = |i: usize, or: f32| words.get(i).and_then(|w| w.parse::<f32>().ok()).unwrap_or(or);
        let t = self.t;
        let done = match words[0].as_str() {
            "bench-saves" | "bench-play" => true,
            "save" => {
                if let Some(w) = world {
                    w.dev_save();
                }
                true
            }
            // `again [menu]`: the newest save loaded (or the main menu) as the pause menu does.
            "again" => {
                if let Some(w) = world {
                    w.dev_again(words.get(1).is_none());
                }
                true
            }
            "god" => {
                if let Some(w) = world {
                    w.dev_god_on();
                }
                true
            }
            "wait" => t >= num(1, 1.0),
            "wait-menu" => world.is_some_and(|w| w.dev_menu_ready() || w.playing()) || t > 300.0,
            "wait-credits" => world.is_some_and(|w| w.dev_credits()) || t > 900.0,
            "wait-play" => world.is_some_and(|w| w.playing()) || t > 300.0,
            "press" => {
                // Let go for a moment after, so that two presses in a row are two.
                let held = num(2, 0.1);
                if t <= held {
                    pad.buttons |= button(words.get(1).map_or("", String::as_str));
                }
                t > held + 0.1
            }
            "hold" => {
                self.hold = (words.len() >= 5).then(|| (num(1, 128.0) as u8, num(2, 128.0) as u8, num(3, 128.0) as u8, num(4, 128.0) as u8));
                self.hold_buttons = words.get(5).map_or(0, |b| button(b));
                true
            }
            "stick" => {
                (pad.lx, pad.ly, pad.rx, pad.ry) = (num(1, 128.0) as u8, num(2, 128.0) as u8, num(3, 128.0) as u8, num(4, 128.0) as u8);
                t >= num(5, 1.0)
            }
            // The view turned to `yaw` (degrees clockwise from north, as `go`) and tilted to
            // `pitch` (degrees, up positive): aiming at a known place.
            "look" => {
                if let Some(w) = world {
                    w.dev_look(num(1, 0.0), num(2, 0.0));
                }
                true
            }
            // The view turned onto an actor's middle, where it is now.
            "craftable" => {
                if let Some(w) = world {
                    w.dev_craftable();
                }
                true
            }
            "aimat" => {
                if let Some((w, id)) = world.and_then(|w| form(w, words.get(1)).map(|id| (w, id))) {
                    // `aimat <ref> [bone words]`: the bone's name with `_` for spaces.
                    let bone = words.get(2).map(|b| b.replace('_', " "));
                    w.dev_aim_at(id, bone.as_deref());
                }
                true
            }
            // The view turned onto world point `x y z` from where the eye is now.
            "aim" => {
                if let Some(w) = world {
                    w.dev_aim([num(1, 0.0), num(2, 0.0), num(3, 0.0)]);
                }
                true
            }
            "stalls" => {
                crate::stallwatch::turn_on();
                true
            }
            "rear" => {
                REAR_TAP.store(true, std::sync::atomic::Ordering::Relaxed);
                true
            }
            "kick" => {
                if let Some(w) = world {
                    crate::info!("Script: kick: {} things", w.dev_kick(num(1, 1.0) as usize));
                }
                true
            }
            "knock" => {
                if let Some(w) = world {
                    crate::info!("Script: knock: {}", w.dev_knock());
                }
                true
            }
            "go" | "in" => {
                let id = words.get(1).and_then(|w| u32::from_str_radix(w, 16).ok());
                if let (Some(w), Some(id)) = (world, id) {
                    w.dev_go(words[0] == "in", id, [num(2, 0.0), num(3, 0.0), num(4, 0.0)], num(5, 0.0));
                }
                true
            }
            // `arena`: into the first test room (`nvv_cooked::interiors::TEST_INTERIORS`), by its
            // start marker facing the fighters; `run VHDTestTrooper01REF.enable` brings one.
            "arena" => {
                if let Some(w) = world {
                    let room = nvv_cooked::interiors::TEST_INTERIORS[0];
                    w.dev_go(true, room, nvv_cooked::interiors::ARENA_START, 90.0);
                }
                true
            }
            // Quick test map: the player beside the Goodsprings gecko den (VCG02), where
            // Sunny Smiles, her dog and the den geckos fight; the controls given back.
            "den" => {
                if let Some(w) = world {
                    match w.dev_form("VCG02Gecko1REF") {
                        Some(gecko) => w.dev_near(gecko, num(1, 900.0), 0.0),
                        None => warn!("Script: den: VCG02Gecko1REF not in the load order"),
                    }
                    w.dev_free();
                }
                true
            }
            "testmap" => {
                if let Some(w) = world {
                    w.dev_testmap();
                }
                true
            }
            "cast" => {
                if let Some(w) = world {
                    w.dev_cast();
                    w.dev_free();
                }
                true
            }
            "where" => {
                if let Some(w) = world {
                    let id = form(w, words.get(1)).unwrap_or(0);
                    w.dev_where(id);
                }
                true
            }
            "state" => {
                if let Some(w) = world {
                    w.dev_state();
                }
                true
            }
            // A conversation on the way is gone through first.
            "walk" | "follow" if world.as_deref_mut().is_some_and(|w| w.dev_talk(None).is_some()) => {
                self.beat += dt;
                if self.beat > 1.2 {
                    pad.buttons |= button("cross");
                    if self.beat > 1.3 {
                        self.beat = 0.0;
                    }
                }
                late(t, num(if words[0] == "walk" { 3 } else { 4 }, 120.0) + 60.0, &words)
            }
            "walk" => match world {
                Some(w) => match form(w, words.get(1)) {
                    Some(r) => match w.dev_walk(r, num(2, 110.0), dt) {
                        Some((buttons, lx, ly)) => {
                            pad.buttons |= buttons;
                            (pad.lx, pad.ly) = (lx, ly);
                            late(t, num(3, 90.0), &words)
                        }
                        None => true,
                    },
                    None => true,
                },
                None => true,
            },
            "follow" => match world {
                Some(w) => {
                    if let Some((buttons, lx, ly)) = form(w, words.get(1)).and_then(|r| w.dev_walk(r, 220.0, dt)) {
                        pad.buttons |= buttons;
                        (pad.lx, pad.ly) = (lx, ly);
                    }
                    let at = form(w, words.get(2)).and_then(|q| w.dev_stage(q));
                    at.is_some_and(|s| s as f32 >= num(3, 0.0)) || late(t, num(4, 120.0), &words)
                }
                None => true,
            },
            // Over once no conversation has been on for two seconds.
            "talk-through" => {
                let on = world.and_then(|w| w.dev_talk(words.get(2).and_then(|n| n.parse().ok())));
                self.quiet = if on.is_some() { 0.0 } else { self.quiet + dt };
                self.beat += dt;
                // A line is left up for a second and a half, a list for one.
                let after = if on == Some(true) { 1.0 } else { 1.5 };
                if on.is_some() && self.beat > after {
                    pad.buttons |= button("cross");
                    if self.beat > after + 0.1 {
                        self.beat = 0.0;
                    }
                }
                self.quiet > 2.0 || late(t, num(1, 120.0), &words)
            }
            "fight" => {
                let on = world.is_some_and(|w| w.dev_foe(num(2, 1500.0)));
                self.quiet = if on { 0.0 } else { self.quiet + dt };
                self.beat = if self.beat > 0.5 { 0.0 } else { self.beat + dt };
                if on {
                    pad.buttons |= button("l");
                    if self.beat < 0.15 {
                        pad.buttons |= button("r");
                    }
                }
                self.quiet > 4.0 || late(t, num(1, 60.0), &words)
            }
            "until-stage" => {
                let at = world.and_then(|w| form(w, words.get(1)).and_then(|q| w.dev_stage(q)));
                at.is_some_and(|s| s as f32 >= num(2, 0.0)) || late(t, num(3, 60.0), &words)
            }
            "route" => {
                if self.route.is_none() {
                    self.route = crate::devroute::Route::read(words.get(1).map_or("", String::as_str));
                    if self.route.is_none() {
                        warn!("Script: no route {words:?}");
                    }
                }
                match (self.route.as_mut(), world) {
                    (Some(r), Some(w)) => {
                        let held = r.step(w, dt);
                        self.pace = if self.real_time { 1.0 } else { r.pace };
                        pad.buttons |= held.unwrap_or(0);
                        if held.is_none() {
                            (self.route, self.pace) = (None, 1.0);
                        }
                        held.is_none()
                    }
                    (r, _) => r.is_none(),
                }
            }
            "until-menu" => {
                let at = world.and_then(|w| w.dev_menu()).unwrap_or(0);
                at as f32 == num(1, 0.0) || late(t, num(2, 60.0), &words)
            }
            // As the Pip-Boy's Drop.
            "drop" => {
                if let Some(w) = world {
                    let id = form(w, words.get(1)).unwrap_or(0);
                    w.dev_drop(id);
                }
                true
            }
            // As a pick on the Pip-Boy's map: the marker's name, or its start.
            "travel" => {
                if let Some(w) = world {
                    w.dev_travel(&words[1..].join(" "));
                }
                true
            }
            // `foes <n> [far]`: the nearest `n` people and creatures here fight the player.
            "foes" => {
                if let Some(w) = world {
                    w.dev_foes(num(1, 8.0) as usize, num(2, 4000.0), num(3, 0.0));
                }
                true
            }
            "run" => {
                if let Some(w) = world {
                    w.dev_run(&words[1..].join(" "));
                }
                true
            }
            "near" | "hour" | "free" | "give" | "term" | "lock" | "use" | "fit" | "wares" => {
                if let Some(w) = world {
                    // A form ID in hex, or an Editor ID (`near VCG02Gecko1REF 900`).
                    let id = words.get(1).and_then(|n| u32::from_str_radix(n, 16).ok().or_else(|| w.dev_form(n))).unwrap_or(0);
                    if id == 0 && words.get(1).is_some() && words[0] != "hour" {
                        warn!("Script: no form {}", words[1]);
                    }
                    match words[0].as_str() {
                        "near" => w.dev_near(id, num(2, 600.0), num(3, 0.0)),
                        "hour" => w.dev_hour(num(1, 12.0)),
                        "give" => w.dev_give(id),
                        "fit" => w.dev_fit(id, num(2, 1.0) as u8),
                        "wares" => w.dev_wares(id),
                        "term" | "lock" | "use" => w.dev_use(&words[0], id),
                        _ => w.dev_free(),
                    }
                }
                true
            }
            "radio" => {
                if let Some(w) = world {
                    w.dev_radio_off();
                }
                true
            }
            "shot" => {
                if t <= dt {
                    self.shot = words.get(1).map(|n| (n.clone(), 8));
                    self.black = 0;
                }
                self.shot.is_none()
            }
            "hear" => {
                if t <= dt {
                    crate::audio::hear(num(2, 8.0));
                }
                match crate::audio::heard() {
                    Some(s) => {
                        let mut wav = Vec::with_capacity(44 + s.len() * 2);
                        let bytes = (s.len() * 2) as u32;
                        let rate = nvv_audio::RATE;
                        for part in [&b"RIFF"[..], &(36 + bytes).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(), &rate.to_le_bytes(), &(rate * 2).to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &bytes.to_le_bytes()] {
                            wav.extend_from_slice(part);
                        }
                        wav.extend(s.iter().flat_map(|v| v.to_le_bytes()));
                        let dir = format!("{}/shots", config::DATA_DIR);
                        let _ = std::fs::create_dir_all(&dir);
                        let r = std::fs::write(format!("{dir}/{}.wav", words.get(1).map_or("heard", |s| s.as_str())), wav);
                        info!("Script: heard {} s: {r:?}", s.len() as f32 / rate as f32);
                        true
                    }
                    None => late(t, num(2, 8.0) + 10.0, &words),
                }
            }
            "stagger" => {
                if let Some(w) = world {
                    w.dev_stagger(num(1, 0.0) as usize);
                }
                true
            }
            "trace-fp" => {
                if let Some(w) = world {
                    w.dev_trace_fp(num(1, 2.0));
                }
                true
            }
            "quit" => {
                info!("Script: finished");
                return false;
            }
            // `keep off`: nothing read from the card is kept, for a comparison.
            // `quality 1`: what is drawn held there; `quality auto`: by the frames' time again.
            // `glow 0.3`: how strong what is bright glows; `imod 00000166`: an image space
            // modifier put on.
            "glow" => {
                if let Some(w) = world {
                    w.dev_glow(num(1, 0.0));
                }
                true
            }
            "imod" => {
                if let Some(w) = world {
                    if let Some(id) = form(w, words.get(1)) {
                        w.dev_imod(id);
                    }
                }
                true
            }
            "quality" => {
                if let Some(w) = world {
                    w.dev_quality(words.get(1).and_then(|q| q.parse().ok()));
                }
                true
            }
            // The clocks asked for once more, and what they are.
            "clocks" => {
                crate::cpu::set_clocks();
                crate::cpu::report_clocks();
                true
            }
            // The frame held so many milliseconds, as a slow read holds it.
            "hang" => {
                std::thread::sleep(std::time::Duration::from_millis(num(1, 400.0) as u64));
                true
            }
            // The heap's memory taken away for good in pieces, as a long evening leaves it: `heap-fill <MiB>`.
            "heap-fill" => {
                let pieces = num(1, 0.0) as usize * 16;
                for _ in 0..pieces {
                    let piece = vec![1u8; 60 << 10];
                    std::hint::black_box(piece.as_ptr());
                    std::mem::forget(piece);
                }
                crate::info!("Script: {} MiB of the heap taken", pieces / 16);
                true
            }
            // Ends the run with a crash dump: where every thread stands (a loading that never ends). `crash <seconds>`
            // does it later, while the script waits for that loading.
            "crash" => {
                let wait = std::time::Duration::from_secs_f32(num(1, 0.0));
                let _ = std::thread::Builder::new().name("nv_crash".into()).stack_size(64 * 1024).spawn(move || {
                    std::thread::sleep(wait);
                    // SAFETY: none: this is the crash asked for.
                    unsafe { std::ptr::write_volatile(std::hint::black_box(8 as *mut u32), 1) };
                });
                true
            }
            // `without sprites sky`: the picture without them, to see what they cost the
            // graphics chip (`nvv_render::without::PARTS`); `without` alone: whole again.
            "without" => {
                let names: Vec<&str> = words[1..].iter().map(|w| w.as_ref()).collect();
                nvv_render::without::leave_out(&names);
                crate::info!("Script: the picture without {names:?}");
                true
            }
            // `smooth 0|1|2`: the Smooth Edges setting, for this start alone.
            "smooth" => {
                if let Some(w) = world {
                    w.dev_smooth(words.get(1).and_then(|q| q.parse().ok()).unwrap_or(2));
                }
                true
            }
            // `vsync 0`: no waiting for the display, to see what a frame costs; `vsync 2` as it is played.
            "vsync" => {
                crate::gfx::lab_swap(num(1, 2.0) as i32);
                true
            }
            // Pixels a level of detail may be off by (`Renderer::lod_pixels`), held: `lodpx`
            // alone gives it back to the quality.
            "lodpx" => {
                if let Some(w) = world {
                    w.dev_lod_px = words.get(1).and_then(|q| q.parse().ok());
                    crate::info!("Script: level of detail pixels {:?}", w.dev_lod_px);
                }
                true
            }
            // The share of the screen's size the world is drawn at, held: `share 0.9`; alone gives it back.
            "share" => {
                if let Some(w) = world {
                    w.dev_share = words.get(1).and_then(|q| q.parse().ok());
                    crate::info!("Script: the world at {:?} of the screen's size", w.dev_share);
                }
                true
            }
            "keep" => {
                crate::mem::KEEP_OFF.store(words.get(1).is_some_and(|w| w == "off"), std::sync::atomic::Ordering::Relaxed);
                if let Some(w) = world.as_ref() {
                    w.balance_memory();
                }
                crate::mem::report_kept();
                true
            }
            // The GPU's memory taken away for good, to see what happens when it runs out:
            // `gpu-fill <MiB>`, from the video memory first, then from vitaGL's share of the RAM.
            "gpu-fill" => {
                let want = words.get(1).and_then(|w| w.parse::<usize>().ok()).unwrap_or(0);
                let mut taken = 0;
                for pool in [crate::sys::VGL_MEM_VRAM, crate::sys::VGL_MEM_RAM] {
                    while taken < want && !unsafe { crate::sys::vglAlloc(1 << 20, pool as _) }.is_null() {
                        taken += 1;
                    }
                }
                crate::info!("Script: {taken} MiB of the GPU's memory taken");
                true
            }
            // `fill <MiB>` of the heap are in use from now on, as after so many quests and places.
            "fill" => {
                let mib = num(1, 19.0) as usize;
                crate::info!("Script: {} of {mib} MiB of the heap filled", crate::spare::fill(mib));
                true
            }
            // The heap's free memory in pieces of `crumbs <KiB>` at most, as after an hour of places.
            "crumbs" => {
                let n = crate::spare::crumbs(num(1, 448.0) as usize);
                crate::info!("Script: the heap broken into {n} pieces");
                true
            }
            "pieces-as-it-was" => {
                crate::spare::AS_IT_WAS.store(words.get(1).is_none_or(|w| w != "off"), std::sync::atomic::Ordering::Relaxed);
                true
            }
            // Who holds the memory now (`crate::memwho`): `who <name>`.
            "who" => {
                let path = format!("{}/who-{}.txt", crate::config::DATA_DIR, words.get(1).map_or("now", |w| w.as_str()));
                match crate::memwho::write(&path) {
                    Ok(()) => crate::info!("Script: memory written to {path}"),
                    Err(e) => crate::error!("Script: {path}: {e}"),
                }
                true
            }
            "real-time" => {
                self.real_time = words.get(1).is_none_or(|w| w != "off");
                true
            }
            "pace" => {
                self.pace = num(1, 1.0);
                true
            }
            "say" => {
                // SAFETY: vitaGL's counters, written by this thread.
                let (frame, spilled) = unsafe { (sys::nvv_unif_frame, sys::nvv_unif_spilled) };
                info!("Script: uniforms: {:.2} MiB in the last frame, {:.1} MiB beside the ring so far", frame as f32 / 1048576.0, spilled as f32 / 1048576.0);
                let b: Vec<u32> = crate::gfx::BEHINDS.iter().map(|b| b.swap(0, std::sync::atomic::Ordering::Relaxed)).collect();
                let w: Vec<u32> = crate::gfx::WAITING.iter().map(|b| b.swap(0, std::sync::atomic::Ordering::Relaxed)).collect();
                crate::info!("Script: frames sent with 0, 1, 2, 3, more pictures waiting: {w:?}");
                #[cfg(target_os = "vita")]
                {
                    let was = crate::cpu::DISPLAY_WAS.load(std::sync::atomic::Ordering::Relaxed);
                    info!("Script: the display queue's thread was started with priority {} on cores {:x}", was >> 16, was & 0xFF);
                }
                info!("Script: pictures ready 0, 1, 2, more refreshes behind their turn since the last: {b:?}");
                true
            }
            other => {
                warn!("Script: no command {other}");
                true
            }
        };
        if done {
            info!("Script: {} ({t:.1} s)", words.join(" "));
            self.lines.pop_front();
            self.t = 0.0;
            (self.beat, self.quiet) = (0.0, 0.0);
        }
        true
    }

    /// The frame is drawn and not shown yet: the picture asked for is read off it.
    pub fn drawn(&mut self) {
        let Some((name, left)) = self.shot.take() else { return };
        // Read back on the last frame only: each read waits for the GPU and made the frames
        // before a shot 60-75 ms (device log 2026-12-17 o191).
        if left > 0 {
            self.shot = Some((name, left - 1));
            return;
        }
        let (w, h) = crate::gfx::screen_size();
        let mut px = vec![0u8; w as usize * h as usize * 4];
        extern "C" {
            fn glReadPixels(x: i32, y: i32, w: i32, h: i32, format: u32, ty: u32, out: *mut u8);
        }
        unsafe { glReadPixels(0, 0, w as i32, h as i32, 0x1908, 0x1401, px.as_mut_ptr()) }; // GL_RGBA, GL_UNSIGNED_BYTE
        // The emulator's read of a frame can come back empty: read again, and say so, for a
        // screen that is black in earnest stays so.
        if px.chunks_exact(4).all(|p| p[0] | p[1] | p[2] == 0) && self.black < 30 {
            self.black += 1;
            self.shot = Some((name, 2));
            return;
        }
        if self.black > 0 {
            info!("Script: {name} was read black {} times{}", self.black, if self.black >= 30 { ": the screen is black" } else { ", then as drawn" });
        }
        let mut head = [0u8; 18];
        head[2] = 2;
        head[12..14].copy_from_slice(&w.to_le_bytes());
        head[14..16].copy_from_slice(&h.to_le_bytes());
        head[16] = 32;
        px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        let dir = format!("{}/shots", config::DATA_DIR);
        let _ = std::fs::create_dir_all(&dir);
        // `name.data`: the same picture under a name VitaLab lets through.
        let file = if name.contains('.') { name.to_string() } else { format!("{name}.tga") };
        if let Err(e) = std::fs::File::create(format!("{dir}/{file}")).and_then(|mut f| f.write_all(&head).and_then(|_| f.write_all(&px))) {
            warn!("Script: {name} not written: {e}");
        }
    }
}
