//! The analog sticks' rest position. A worn Vita stick rests off the middle (128): past the
//! dead zone it turned the view by itself (the player's view looked down without a touch,
//! device 2026-11-30). Where a stick settles right after it is let go (or at start-up,
//! before it is touched) becomes its middle. Every number is [design].
//!
//! Learning from any still reading near the middle was wrong: a gentle push held while
//! walking (156, device 2026-12-01) became the "middle", and the real middle then read as a
//! push the other way, the player walking by itself. Now only a settle after a release
//! counts: the stick came back from far out and stopped.

/// The most a rest position may be off 128 (a worn stick; more is a push).
const NEAR: f32 = 24.0;
/// A reading this far from 128 or more is the stick pushed out (its release follows).
const FAR: f32 = 60.0;
/// Raw steps a resting stick's reading wanders.
const WANDER: i16 = 3;
/// Seconds it must stay put before its place counts as rest.
const REST: f32 = 0.3;
/// The settle must come this soon after the stick was out (seconds).
const AFTER_RELEASE: f32 = 1.0;

/// A stick that has not moved at all for this long since the game started rests where it is,
/// however far off (up to [`START_NEAR`]): nobody holds one that still from the first
/// frame (a right stick resting past [`NEAR`] tilted the view to the sky, device 2026-12-22).
const START_REST: f32 = 3.0;
const START_NEAR: f32 = 100.0;

/// The four axes (left x, left y, right x, right y).
#[derive(Clone, Copy, Debug)]
pub struct Sticks {
    centre: [f32; 4],
    last: [u8; 4],
    still: [f32; 4],
    /// Seconds since the axis was last out ([`FAR`]); `None` once the settle after it was
    /// learned. Starts at 0: the first still reading at start-up is a rest too.
    since_out: [Option<f32>; 4],
    /// Its first reading, while it has not left it ([`START_REST`]).
    first: [Option<u8>; 4],
    begun: bool,
}

impl Default for Sticks {
    fn default() -> Self {
        Sticks { centre: [128.0; 4], last: [128; 4], still: [0.0; 4], since_out: [Some(0.0); 4], first: [None; 4], begun: false }
    }
}

impl Sticks {
    /// One frame's raw readings; back come the readings about the learned middles (128 at rest).
    pub fn feed(&mut self, raw: [u8; 4], dt: f32) -> [u8; 4] {
        let mut out = [128u8; 4];
        let dt = dt.max(0.0);
        if !std::mem::replace(&mut self.begun, true) {
            self.first = raw.map(Some);
        }
        for k in 0..4 {
            let off = (f32::from(raw[k]) - 128.0).abs();
            if off >= FAR {
                self.since_out[k] = Some(0.0);
            } else if let Some(t) = self.since_out[k].as_mut() {
                *t += dt;
            }
            if (i16::from(raw[k]) - i16::from(self.last[k])).abs() <= WANDER {
                self.still[k] += dt;
            } else {
                self.still[k] = 0.0;
                self.last[k] = raw[k];
            }
            let settled = self.still[k] >= REST && off <= NEAR;
            if settled && self.since_out[k].is_some_and(|t| t <= AFTER_RELEASE + REST) {
                self.centre[k] = f32::from(self.last[k]);
                self.since_out[k] = None;
            }
            if self.first[k].is_some_and(|f| (i16::from(raw[k]) - i16::from(f)).abs() > WANDER) {
                self.first[k] = None;
            }
            if self.first[k].is_some() && self.still[k] >= START_REST {
                if off > NEAR && off <= START_NEAR {
                    self.centre[k] = f32::from(self.last[k]);
                    self.since_out[k] = None;
                }
                self.first[k] = None;
            }
            out[k] = (f32::from(raw[k]) - self.centre[k] + 128.0).round().clamp(0.0, 255.0) as u8;
        }
        out
    }

    pub fn centres(&self) -> [f32; 4] {
        self.centre
    }
}

/// Where the player's body faces in the third person with "360 Movement" on: the way it
/// goes, turning there in about a fifth of a second; standing, it stays; not `free`, where
/// the player looks [design: the original turns the body with the view].
pub fn body_turn(now: f32, velocity: [f32; 2], look: f32, free: bool, dt: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let speed = velocity[0].hypot(velocity[1]);
    let goal = match free {
        true if speed > 20.0 => velocity[1].atan2(velocity[0]),
        true => return now,
        false => look,
    };
    let off = (goal - now + PI).rem_euclid(TAU) - PI;
    // Back behind the sights faster than it turns to walk.
    let step = off * (1.0 - (-(if free { 12.0 } else { 25.0 }) * dt).exp());
    (now + step + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    #[test]
    fn a_stick_that_never_moved_since_the_start_rests_where_it_is() {
        let mut s = Sticks::default();
        let mut out = [0; 4];
        for f in 0..100 {
            out = s.feed([128, 128, 128, 48 + (f % 2) as u8], DT);
        }
        assert!((i16::from(out[3]) - 128).abs() <= 2, "{out:?}");
        // One that moved in that time is a push, however still it is held after.
        let mut s = Sticks::default();
        for f in 0..200 {
            out = s.feed([128, 128, 128, if f < 30 { 128 } else { 48 }], DT);
        }
        assert_eq!(out[3], 48);
    }

    #[test]
    fn a_stick_resting_off_the_middle_becomes_the_middle() {
        let mut s = Sticks::default();
        let mut out = [0; 4];
        // At start-up, the right stick's y at rest at 150 (past the dead zone).
        for f in 0..30 {
            out = s.feed([128, 128, 129, 150 + (f % 2) as u8], DT);
        }
        assert!((i16::from(out[3]) - 128).abs() <= 2, "{out:?}");
        // Pushed out and let go: it settles at 146 this time, and that is the middle now.
        for _ in 0..5 {
            s.feed([128, 128, 128, 240], DT);
        }
        for _ in 0..20 {
            out = s.feed([128, 128, 128, 146], DT);
        }
        assert!((i16::from(out[3]) - 128).abs() <= 1, "{out:?}");
        // A push from there is a push.
        let pushed = s.feed([128, 128, 128, 230], DT);
        assert!(pushed[3] > 195);
    }

    #[test]
    fn a_held_push_is_not_rest() {
        let mut s = Sticks::default();
        let mut out = [0; 4];
        for _ in 0..150 {
            out = s.feed([255, 128, 128, 128], DT);
        }
        assert_eq!(out[0], 255);
        // Nor a moving stick near the middle.
        let mut t = Sticks::default();
        for f in 0..150u32 {
            out = t.feed([128, (110 + (f * 7) % 40) as u8, 128, 128], DT);
        }
        assert_eq!(t.centres()[1], 128.0);
    }

    #[test]
    fn a_gentle_push_held_while_walking_is_not_rest() {
        let mut s = Sticks::default();
        // At rest at start-up, then eased forward to 150 and held there for seconds.
        for _ in 0..30 {
            s.feed([128; 4], DT);
        }
        let mut out = [0; 4];
        for v in 128..=150u8 {
            out = s.feed([v, 128, 128, 128], DT);
        }
        for _ in 0..150 {
            out = s.feed([150, 128, 128, 128], DT);
        }
        assert_eq!(s.centres()[0], 128.0);
        assert_eq!(out[0], 150);
    }

    #[test]
    fn the_body_turns_the_way_it_goes() {
        let turn = |from: f32, v: [f32; 2], look: f32, free: bool| (0..60).fold(from, |y, _| body_turn(y, v, look, free, DT));
        // Walking toward the view: it faces it (-x); standing it stays; attacking it looks ahead.
        assert!(turn(0.1, [-200.0, 0.0], 0.0, true).abs() > 3.1);
        assert_eq!(turn(1.0, [0.0, 0.0], 0.0, true), 1.0);
        assert!((turn(3.0, [-200.0, 0.0], 0.5, false) - 0.5).abs() < 0.01);
        // The short way round across the half turn.
        assert!(body_turn(3.1, [-1000.0, -50.0], 0.0, true, DT).abs() >= 3.1);
    }
}
