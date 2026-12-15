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
    /// Shadows of people at once: this many fewer.
    pub fewer_shadows: usize,
}

/// The most and the least that is drawn.
const BEST: (f32, f32) = (3500.0, 2.5);
const LEAST: (f32, f32) = (2000.0, 4.0);

#[derive(Debug)]
pub struct Quality {
    /// 1 the best, 0 the least.
    at: f32,
    frames: u32,
    late: u32,
    good: u32,
    patience: u32,
    /// Windows since the last step up.
    since_up: u32,
    /// Held where it is (tests).
    pub held: bool,
}

impl Default for Quality {
    fn default() -> Self {
        Quality { at: 1.0, frames: 0, late: 0, good: 0, patience: PATIENCE, since_up: u32::MAX, held: false }
    }
}

impl Quality {
    pub fn at(&self) -> f32 {
        self.at
    }

    /// Stays at `at` from now on.
    pub fn hold(&mut self, at: f32) {
        *self = Quality { at: at.clamp(0.0, 1.0), held: true, ..Quality::default() };
    }

    /// One frame of play, `late` when it took longer than its time. True when what is drawn
    /// changes with it.
    pub fn frame(&mut self, late: bool) -> bool {
        if self.held {
            return false;
        }
        self.frames += 1;
        self.late += late as u32;
        // Too many already: not waited for the window's end.
        if self.late >= TOO_MANY {
            (self.frames, self.late, self.good) = (0, 0, 0);
            if self.since_up <= PATIENCE {
                self.patience = (self.patience * 2).min(MOST_PATIENCE);
            }
            self.since_up = u32::MAX;
            return self.step(-DOWN);
        }
        if self.frames < WINDOW {
            return false;
        }
        self.good = if self.late <= FEW { self.good + 1 } else { 0 };
        (self.frames, self.late) = (0, 0);
        self.since_up = self.since_up.saturating_add(1);
        if self.at < 1.0 && self.good >= self.patience {
            (self.good, self.since_up) = (0, 0);
            return self.step(UP);
        }
        false
    }

    /// Another place: what was learned of the last one is forgotten, what is drawn stays.
    pub fn moved(&mut self) {
        (self.frames, self.late, self.good, self.patience, self.since_up) = (0, 0, 0, PATIENCE, u32::MAX);
    }

    fn step(&mut self, by: f32) -> bool {
        let before = self.at;
        self.at = (self.at + by).clamp(0.0, 1.0);
        self.at != before
    }

    pub fn reach(&self) -> Reach {
        let mix = |best: f32, least: f32| least + (best - least) * self.at;
        Reach { small: mix(BEST.0, LEAST.0), pixels: mix(BEST.1, LEAST.1), fewer_shadows: if self.at < 0.5 { 1 } else { 0 } }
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
        assert_eq!(q.reach(), Reach { small: 3500.0, pixels: 2.5, fewer_shadows: 0 });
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
        assert_eq!((q.at(), q.reach().small, q.reach().fewer_shadows), (0.0, 2000.0, 1));
        q.moved();
        play(&mut q, 80, 1.0);
        assert_eq!(q.at(), 1.0);
    }

    #[test]
    fn held_it_stays() {
        let mut q = Quality::default();
        q.hold(0.5);
        assert!(!(0..1000).any(|_| q.frame(true)));
        assert_eq!(q.at(), 0.5);
    }
}
