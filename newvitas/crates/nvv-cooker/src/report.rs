// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What the cooker tells the window over it (nvv-cooker-ui, which starts it with `--ui`): lines beginning with `@`,
//! a word, and its values between tabs, among the text it says to anyone. And how long the rest will take.

use crate::{State, Step};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(false);

pub fn turn_on() {
    ON.store(true, Ordering::Relaxed);
}

/// Whether a window listens: nothing is asked then, and nothing waits for Enter.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn tell(word: &str, values: &[&str]) {
    if on() {
        let line: String = values.iter().map(|v| format!("\t{}", v.replace(['\t', '\r', '\n'], " "))).collect();
        println!("@{word}{line}");
        let _ = std::io::stdout().flush();
    }
}

/// Each step's seconds in a full cook (Ryzen, 16 threads, 5 side by side, 2026-12-25): the first guess on a PC that
/// has not cooked yet.
const USUAL: [(&str, f32); 58] = [
    ("logic", 1.0), ("survey", 3.0), ("navpieces", 5.0), ("lips", 7.0), ("gamesnap", 8.0), ("voices", 10.0),
    ("scopes", 1.0), ("pools", 2.0), ("footsteps", 1.0), ("marks", 1.0), ("opening", 4.0), ("spawns", 2.0),
    ("placedfx", 16.0), ("impactfx", 3.0), ("idles", 10.0), ("soun", 4.0), ("levels", 3.0), ("ambient", 12.0), ("objects", 38.0), ("destruct", 7.0),
    ("navcook", 42.0), ("blastfx", 6.0), ("loot", 19.0), ("weapons", 189.0), ("firstperson", 6.0), ("lockpick", 8.0),
    ("music", 10.0), ("loose", 127.0), ("achievements", 1.0), ("radio", 21.0), ("actors", 397.0), ("gore", 12.0),
    ("hostility", 12.0), ("arms", 12.0), ("creatureattacks", 50.0), ("dialogue", 126.0), ("creator", 559.0), ("world", 556.0),
    ("places", 1.0), ("air", 1.0), ("imads", 1.0), ("cjkfont", 1.0), ("pipboy", 1.0), ("lockmat", 1.0),
    ("weatherfx", 1.0), ("loading", 1.0), ("lamps", 2.0), ("texpak", 151.0), ("pictures", 2.0), ("close", 15.0), ("finer", 30.0), ("newer", 1.0),
    ("bodies", 3.0), ("imposters", 3.0), ("moreweapons", 15.0), ("moresounds", 15.0),
    ("props", 12.0), ("seams", 40.0),
];

/// The same for mods with a plugin, over the game's finished cook (2026-12-26, Weapon Mods Expanded; the others as [`USUAL`]).
const USUAL_MODS: [(&str, f32); 52] = [
    ("logic", 1.0), ("pictures", 1.0), ("navpieces", 2.0), ("survey", 3.0), ("gamesnap", 6.0), ("pools", 3.0),
    ("scopes", 2.0), ("impactfx", 1.0), ("marks", 1.0), ("radio", 10.0), ("opening", 2.0), ("spawns", 2.0),
    ("idles", 4.0), ("footsteps", 8.0), ("objects", 13.0), ("destruct", 2.0), ("soun", 16.0), ("levels", 4.0), ("blastfx", 2.0),
    ("actors", 27.0), ("creator", 15.0), ("weapons", 28.0), ("firstperson", 4.0), ("ambient", 20.0),
    ("hostility", 6.0), ("arms", 4.0), ("lockpick", 4.0), ("loose", 11.0), ("gore", 2.0), ("loot", 14.0),
    ("world", 32.0), ("places", 2.0), ("lamps", 4.0), ("music", 7.0), ("creatureattacks", 13.0), ("placedfx", 30.0),
    ("imads", 1.0), ("air", 5.0), ("navcook", 14.0), ("pipboy", 5.0), ("cjkfont", 1.0), ("weatherfx", 1.0),
    ("lockmat", 1.0), ("dialogue", 34.0), ("loading", 7.0), ("texpak", 6.0), ("close", 1.0), ("finer", 1.0),
    ("bodies", 3.0), ("imposters", 3.0), ("props", 4.0), ("seams", 10.0),
];

/// How long the steps take here: as the last cook on this PC had them, else [`USUAL`].
pub struct Times {
    secs: HashMap<String, f32>,
    file: PathBuf,
}

impl Times {
    /// `kind`: the plain game's and the mods' are not alike.
    pub fn read(here: &Path, kind: &str) -> Times {
        let file = here.join(format!("times-{kind}.txt"));
        let mut secs: HashMap<String, f32> = USUAL.iter().chain(USUAL_MODS.iter().filter(|_| kind == "mods")).map(|(n, s)| (n.to_string(), *s)).collect();
        for l in std::fs::read_to_string(&file).unwrap_or_default().lines() {
            if let Some((n, s)) = l.split_once(' ').and_then(|(n, s)| Some((n, s.trim().parse::<f32>().ok().filter(|s| (0.0..1e5).contains(s))?))) {
                secs.insert(n.to_string(), s);
            }
        }
        Times { secs, file }
    }

    pub fn of(&self, step: &str) -> f32 {
        self.secs.get(step).copied().unwrap_or(5.0).max(0.5)
    }

    pub fn took(&mut self, step: &str, secs: f32) {
        self.secs.insert(step.to_string(), secs);
    }

    pub fn keep(&self) {
        let mut all: Vec<_> = self.secs.iter().map(|(n, s)| format!("{n} {s:.1}\n")).collect();
        all.sort();
        let _ = std::fs::write(&self.file, all.concat());
    }
}

/// A cook as it goes: what is over, what runs since when.
pub struct Pace {
    /// Seconds the finished steps were thought to take, and took.
    thought: f32,
    took: f32,
    pub running: Vec<(usize, Instant)>,
}

impl Pace {
    pub fn new() -> Pace {
        Pace { thought: 0.0, took: 0.0, running: Vec::new() }
    }

    pub fn done(&mut self, k: usize, thought: f32, took: f32) {
        self.running.retain(|r| r.0 != k);
        self.thought += thought;
        self.took += took;
    }

    /// How much slower than thought it goes (a minute's worth of steps before it is believed).
    fn factor(&self) -> f32 {
        ((self.took + 60.0) / (self.thought + 60.0)).clamp(0.2, 8.0)
    }

    /// Seconds left: the steps not done, played through in `order` with `jobs` side by side, each after those it
    /// waits for.
    pub fn left(&self, steps: &[Step], state: &[State], order: &[usize], times: &Times, jobs: usize) -> f32 {
        let f = self.factor();
        let mut state = state.to_vec();
        let mut now: Vec<(usize, f32)> = self
            .running
            .iter()
            .map(|(k, since)| {
                let (whole, gone) = (times.of(&steps[*k].name) * f, since.elapsed().as_secs_f32());
                // One over its time is thought to need a tenth of it more.
                (*k, (whole - gone).max(gone.min(whole) * 0.1))
            })
            .collect();
        let mut t = 0.0;
        loop {
            while now.len() < jobs.max(1) {
                let ready = |k: &usize| state[*k] == State::Waiting && steps[*k].after.iter().all(|&a| state[a] == State::Done);
                let Some(k) = order.iter().copied().find(ready) else { break };
                state[k] = State::Running;
                now.push((k, times.of(&steps[k].name) * f));
            }
            let Some(next) = now.iter().map(|n| n.1).min_by(f32::total_cmp) else { return t };
            t += next;
            for n in &mut now {
                n.1 -= next;
                if n.1 <= 0.01 {
                    state[n.0] = State::Done;
                }
            }
            now.retain(|n| n.1 > 0.01);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_left_goes_by_what_waits_for_what_and_by_this_pcs_pace() {
        let steps = crate::parse_steps("a t\nb[a] t\nc[a] t\nd[b+c] t").unwrap();
        let mut times = Times { secs: HashMap::new(), file: PathBuf::new() };
        for (n, s) in [("a", 60.0), ("b", 30.0), ("c", 100.0), ("d", 10.0)] {
            times.took(n, s);
        }
        let near = |a: f32, b: f32| (a - b).abs() < 1.0;
        let order = [0, 1, 2, 3];
        let mut pace = Pace::new();
        let mut state = vec![State::Waiting; 4];
        assert!(near(pace.left(&steps, &state, &order, &times, 4), 170.0));
        assert!(near(pace.left(&steps, &state, &order, &times, 1), 200.0));
        // The first took twice as long: half of that is believed after a minute's worth.
        state[0] = State::Done;
        pace.done(0, 60.0, 120.0);
        assert!(near(pace.left(&steps, &state, &order, &times, 4), 165.0));
        assert_eq!(pace.left(&steps, &[State::Done; 4], &order, &times, 4), 0.0);
    }

    #[test]
    fn every_step_has_a_usual_time() {
        let steps = crate::parse_steps(crate::STEPS).unwrap();
        for s in &steps {
            assert!(USUAL.iter().any(|(n, _)| *n == s.name), "{}", s.name);
        }
    }
}
