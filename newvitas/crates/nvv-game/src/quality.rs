// SPDX-License-Identifier: GPL-3.0-or-later
//! How much of the far world is drawn, by how well the frames keep to their time: all of it
//! while they do, less of the clutter and of the far detail where they do not. The large
//! objects (buildings, rocks, bridges), those of a middle size (lamp posts, cars, trees), the
//! distant land and people are drawn as far as ever: only litter goes sooner.
//!
//! The Vita is known to keep 30 frames a second in most places and not in the densest (New
//! Vitas's README); one fixed distance is either too short for the first or too long for the
//! second.

/// Frames looked at together: two seconds.
const WINDOW: u32 = 60;
/// So many late ones in a window are a place too heavy, not a read or a save.
const TOO_MANY: u32 = 9;
/// Behind a loading picture nothing has been seen yet: for so many frames of a new place, so
/// many late ones are enough, and what is drawn follows at once. The Tops took three seconds of
/// 20 frames a second to come down two steps (the Vita, 2026-12-25).
const FRESH: u32 = 60;
const TOO_MANY_FRESH: u32 = 4;
/// So many late ones in each of two windows on end: not a read either, but a picture a little
/// too heavy, which misses a refresh on a beat (the Strip's fight: one of 50 ms every half a
/// second, the Vita, 2026-12-25).
const STEADY: u32 = 3;
/// A window with at most so many is a good one.
const FEW: u32 = 1;
/// A step down, and up.
const DOWN: f32 = 0.25;
const UP: f32 = 0.125;
/// Good windows before a step up, at first and at most: each step up that was one too many
/// doubles it.
const PATIENCE: u32 = 4;
const MOST_PATIENCE: u32 = 64;

/// What to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// How far small objects are drawn, units: litter, bottles, stones.
    pub small: f32,
    /// How far off a level of detail may look, pixels.
    pub pixels: f32,
    /// The same for people and what they hold.
    pub people: f32,
    /// Shadows of people at once: this many fewer.
    pub fewer_shadows: usize,
    /// How much of the bright spots' glow is left, 1 all of it. It goes last, on the lowest
    /// step: 1.6 frames a second in the Lucky 38's Securitron basement (the Vita, 2026-12-26).
    pub glow: f32,
    /// Whether edges are made smooth (`nvv_render`'s softener), where that is wished for
    /// ([`Quality::soften`]). It goes first of all and comes back last: nothing is lost by
    /// it where the GPU has time left (Hidden Valley's bunker: 30 frames a second with and without),
    /// and 4 to 5 frames a second where it has none (Jacobstown's forest, the wide view from a
    /// hill; the Vita, 2026-12-27).
    pub soft: bool,
}

/// The most and the least that is drawn. The level of detail stays where it is at every
/// step: a coarser one saved 3% to 5% of the triangles (`nvv_render::cooked::LOD_PIXELS`) and
/// changed the shape of everything in view at once, each time the step was taken (device logs
/// of 2026-12-18 show two to three steps in the first seconds on the Strip). One pixel, not
/// the renderer's 2.5: levels change 2.5 times farther off, where a change is not seen, and
/// on the Vita the same frames cost the same (claude-vis-20261218 lodab-vd3: Strip 29.60
/// against 29.44 FPS, Caesar's tent 29.80 against 29.76, same route and binary).
const BEST: (f32, f32) = (3500.0, 1.0);
const LEAST: (f32, f32) = (2000.0, 1.0);
/// People: a third of a fight's triangles. They change level one at a time, each at its own
/// distance, and the way there is gone over a second as the small objects' is.
const PEOPLE: (f32, f32) = (1.5, 3.0);
/// So much more on the way from the last step but one to the last, where a room full of robots is
/// still too much (the Lucky 38's Securitron basement).
const PEOPLE_LAST: f32 = 1.0;
/// How fast what is drawn follows a step, a share of the whole a frame: a step of [`DOWN`]
/// over a second, so the edge of the small objects moves out or in by some 12 units a frame
/// and they come or go one at a time, not hundreds in one frame.
const GLIDE: f32 = DOWN / 30.0;

#[derive(Debug)]
pub struct Quality {
    /// 1 the best, 0 the least.
    at: f32,
    /// What is drawn: follows `at` by [`GLIDE`] a frame.
    shown: f32,
    frames: u32,
    late: u32,
    good: u32,
    /// Windows on end with [`STEADY`] late ones.
    steady: u32,
    patience: u32,
    /// Windows since the last step up.
    since_up: u32,
    /// Frames left of a new place's first ([`FRESH`]).
    fresh: u32,
    /// Smooth edges are wished for (the player's setting): the first step down is then theirs.
    pub soften: bool,
    /// They have been taken.
    rough: bool,
    /// Held where it is (tests).
    pub held: bool,
}

impl Default for Quality {
    fn default() -> Self {
        Quality { at: 1.0, shown: 1.0, frames: 0, late: 0, good: 0, steady: 0, patience: PATIENCE, since_up: u32::MAX, fresh: 0, soften: false, rough: false, held: false }
    }
}

impl Quality {
    pub fn at(&self) -> f32 {
        self.at
    }

    /// Stays at `at` from now on.
    pub fn hold(&mut self, at: f32) {
        let at = at.clamp(0.0, 1.0);
        *self = Quality { at, shown: at, held: true, ..Quality::default() };
    }

    /// One frame of play, `late` when it took longer than its time. True when what is drawn
    /// changes with it.
    pub fn frame(&mut self, late: bool) -> bool {
        if self.held {
            return false;
        }
        let fresh = self.fresh > 0;
        self.fresh = self.fresh.saturating_sub(1);
        self.shown = if fresh { self.at } else if self.shown < self.at { (self.shown + GLIDE).min(self.at) } else { (self.shown - GLIDE).max(self.at) };
        self.frames += 1;
        self.late += late as u32;
        let full = self.frames >= WINDOW;
        if full {
            self.steady = if self.late >= STEADY { self.steady + 1 } else { 0 };
        }
        // Too many already: not waited for the window's end.
        if self.steady >= 2 || self.late >= if fresh { TOO_MANY_FRESH } else { TOO_MANY } {
            (self.frames, self.late, self.good, self.steady) = (0, 0, 0, 0);
            if self.since_up <= PATIENCE {
                self.patience = (self.patience * 2).min(MOST_PATIENCE);
            }
            self.since_up = u32::MAX;
            if self.soften && !self.rough {
                self.rough = true;
                return true;
            }
            return self.step(-DOWN);
        }
        if !full {
            return false;
        }
        self.good = if self.late <= FEW { self.good + 1 } else { 0 };
        (self.frames, self.late) = (0, 0);
        self.since_up = self.since_up.saturating_add(1);
        let rough = self.soften && self.rough;
        if (self.at < 1.0 || rough) && self.good >= self.patience {
            (self.good, self.since_up) = (0, 0);
            if self.at < 1.0 {
                return self.step(UP);
            }
            self.rough = false;
            return true;
        }
        false
    }

    /// Another place: what was learned of the last one is forgotten, what is drawn stays; only
    /// smooth edges are tried anew (the change is behind the loading picture).
    pub fn moved(&mut self) {
        (self.frames, self.late, self.good, self.steady, self.patience, self.since_up) = (0, 0, 0, 0, PATIENCE, u32::MAX);
        (self.fresh, self.rough) = (FRESH, false);
    }

    fn step(&mut self, by: f32) -> bool {
        let before = self.at;
        self.at = (self.at + by).clamp(0.0, 1.0);
        self.at != before
    }

    pub fn reach(&self) -> Reach {
        let mix = |best: f32, least: f32, at: f32| least + (best - least) * at;
        Reach { small: mix(BEST.0, LEAST.0, self.shown), pixels: mix(BEST.1, LEAST.1, self.at), people: mix(PEOPLE.0, PEOPLE.1, self.shown) + PEOPLE_LAST * (1.0 - self.shown / DOWN).max(0.0), fewer_shadows: if self.at < 0.5 { 1 } else { 0 }, glow: (self.shown / DOWN).clamp(0.0, 1.0), soft: self.soften && !self.rough }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `seconds` of a place that keeps its time up to quality `bears`.
    fn play(q: &mut Quality, seconds: u32, bears: f32) -> u32 {
        (0..seconds * 30).filter(|_| { let late = q.at() > bears; q.frame(late) }).count() as u32
    }

    #[test]
    fn a_light_place_is_drawn_whole() {
        let mut q = Quality::default();
        assert_eq!(play(&mut q, 600, 1.0), 0);
        assert_eq!(q.reach(), Reach { small: 3500.0, pixels: 1.0, people: 1.5, fewer_shadows: 0, glow: 1.0, soft: false });
        // One late frame in a while, a read or a save, changes nothing.
        assert!(!(0..9000).any(|i| q.frame(i % 40 == 0)));
    }

    #[test]
    fn a_heavy_place_is_light_enough_in_a_second_and_does_not_flicker() {
        let mut q = Quality::default();
        play(&mut q, 2, 0.5);
        assert_eq!(q.at(), 0.5);
        // Ten minutes there: tried again ever more seldom.
        let changes = play(&mut q, 600, 0.5);
        assert!(changes <= 20, "{changes}");
        assert!(q.at() <= 0.625);
    }

    #[test]
    fn what_was_taken_comes_back_where_there_is_room() {
        let mut q = Quality::default();
        play(&mut q, 10, -1.0);
        assert_eq!((q.at(), q.reach().small, q.reach().fewer_shadows, q.reach().glow, q.reach().people), (0.0, 2000.0, 1, 0.0, 4.0));
        assert_eq!(q.reach().pixels, 1.0);
        q.moved();
        play(&mut q, 80, 1.0);
        assert_eq!(q.at(), 1.0);
    }

    #[test]
    fn a_new_place_too_heavy_is_light_enough_at_once() {
        let mut q = Quality::default();
        q.moved();
        // Two steps in eight late frames, drawn at once.
        for _ in 0..9 {
            q.frame(q.at() > 0.5);
        }
        assert_eq!((q.at(), q.reach().small), (0.5, 2750.0));
        // A late frame or two of a new place's first change nothing.
        let mut q = Quality::default();
        q.moved();
        assert!(!(0..90).any(|i| q.frame(i < 3)));
    }

    #[test]
    fn a_late_frame_on_a_steady_beat_is_answered() {
        // One in fourteen, for as long as all is drawn.
        let mut q = Quality::default();
        for i in 0..240 {
            q.frame(i % 14 == 0 && q.at() > 0.75);
        }
        assert_eq!(q.at(), 0.75);
        assert!(q.reach().people > 1.8 && q.reach().people < 2.0);
        // A burst in one window alone, a load say, is not.
        let mut q = Quality::default();
        assert!(!(0..600).any(|i| q.frame(i < 5)));
    }

    #[test]
    fn smooth_edges_go_first_and_come_back_last() {
        // Too heavy with them alone: gone within ten late frames, nothing else for them, and not
        // on and off all the time.
        let mut q = Quality { soften: true, ..Quality::default() };
        assert!(q.reach().soft);
        let (mut changes, mut was) = (0, true);
        for i in 0..10 * 60 * 30 {
            q.frame(q.reach().soft);
            changes += u32::from(q.reach().soft != was);
            was = q.reach().soft;
            assert!(q.at() == 1.0 && (i != 9 || !was));
        }
        assert!((1..=20).contains(&changes), "{changes}");
        // Too heavy without them as well: the rest goes as ever, and is back before them.
        let mut q = Quality { soften: true, ..Quality::default() };
        play(&mut q, 3, 0.5);
        assert_eq!((q.at(), q.reach().soft), (0.5, false));
        for _ in 0..80 * 30 {
            q.frame(false);
            assert!(!q.reach().soft || q.at() == 1.0);
        }
        assert!(q.reach().soft);
        // Tried anew in the next place; and never there unasked.
        play(&mut q, 1, 0.75);
        q.moved();
        assert!(q.reach().soft);
        q.soften = false;
        assert!(!q.reach().soft);
    }

    #[test]
    fn held_it_stays() {
        let mut q = Quality::default();
        q.hold(0.5);
        assert!(!(0..1000).any(|_| q.frame(true)));
        assert_eq!(q.at(), 0.5);
    }

    #[test]
    fn a_step_is_drawn_over_a_second() {
        let mut q = Quality::default();
        // Nine late frames: one step down, what is drawn not yet.
        for _ in 0..9 {
            q.frame(true);
        }
        assert_eq!(q.at(), 0.75);
        let first = q.reach().small;
        assert!(first > 3400.0, "{first}");
        let mut last = first;
        for _ in 0..40 {
            q.frame(false);
            let now = q.reach().small;
            assert!(last - now <= 1500.0 * GLIDE + 0.01, "{last} {now}");
            last = now;
        }
        assert_eq!(last, 3125.0);
        assert_eq!(q.reach().pixels, 1.0);
    }
}
