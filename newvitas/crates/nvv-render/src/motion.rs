//! Test builds: how evenly those who walk move from one drawn frame to the next.
//! A walker whose place is moved in other steps than the frames are drawn in is seen to jump, however
//! steady the frame rate; the frame times do not show it.

use glam::Vec3;
use std::collections::HashMap;

/// Slower than this (units a second) is standing.
const WALKS: f32 = 20.0;
/// Not drawn for longer than this (seconds) is seen anew.
const GAP: f32 = 0.15;
/// Further in one frame is a place given by the game (a door, a script), not a step.
const PLACED: f32 = 300.0;

struct Seen {
    seconds: f32,
    pos: Vec3,
    yaw: f32,
    /// Its speed over the ground, evened out over some ten frames; 0 while it stands.
    speed: f32,
    /// Frames in a row it stood still since it last moved.
    still: u32,
}

/// What was seen since the last report.
#[derive(Default, Debug, PartialEq, Clone)]
pub struct Report {
    /// Times anybody was drawn, walking or not.
    pub seen: u32,
    /// Frames of walkers looked at.
    pub steps: u32,
    /// Stood for one to four frames in the middle of its walk.
    pub halts: u32,
    /// Went more than twice as far as its speed gives.
    pub leaps: u32,
    /// The longest leap, units beyond the step it should have made.
    pub worst: f32,
    /// Whose that was, from where to where.
    pub worst_of: Option<(usize, Vec3, Vec3)>,
    /// Turned by more than 25 degrees in one frame.
    pub snaps: u32,
    /// Put elsewhere by the game.
    pub placed: u32,
}

thread_local! {
    /// The world's people, as the main thread draws them.
    pub static WORLD: std::cell::RefCell<Motion> = std::cell::RefCell::new(Motion::default());
}

#[derive(Default)]
pub struct Motion {
    seen: HashMap<usize, Seen>,
    now: Report,
}

impl Motion {
    /// Actor `i` (any number that is its own) is drawn at `pos`, `seconds` on the game's clock.
    pub fn drawn(&mut self, i: usize, seconds: f32, pos: Vec3, yaw: f32) {
        self.now.seen += 1;
        let new = Seen { seconds, pos, yaw, speed: 0.0, still: 0 };
        let Some(s) = self.seen.get_mut(&i) else {
            self.seen.insert(i, new);
            return;
        };
        let dt = seconds - s.seconds;
        // Drawn twice in one frame.
        if dt == 0.0 {
            return;
        }
        if !(0.0..GAP).contains(&dt) {
            *s = new;
            return;
        }
        let step = (pos - s.pos).truncate().length();
        let turn = (yaw - s.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        if step > PLACED {
            self.now.placed += 1;
            *s = new;
            return;
        }
        self.now.snaps += u32::from(turn.abs() > 25f32.to_radians());
        let speed = step / dt;
        if speed < WALKS {
            s.still += 1;
            if s.still > 4 {
                s.speed = 0.0;
            }
        } else {
            if s.speed > 0.0 {
                self.now.steps += 1;
                self.now.halts += u32::from(s.still > 0);
                let over = step - s.speed * dt;
                if speed > 2.0 * s.speed && over > 2.0 {
                    self.now.leaps += 1;
                    if over > self.now.worst {
                        self.now.worst = over;
                        self.now.worst_of = Some((i, s.pos, pos));
                    }
                }
                s.speed += (speed - s.speed) * 0.1;
            } else {
                s.speed = speed;
            }
            s.still = 0;
        }
        (s.seconds, s.pos, s.yaw) = (seconds, pos, yaw);
    }

    /// What was seen since the last call.
    pub fn take(&mut self) -> Report {
        std::mem::take(&mut self.now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two seconds at 30 frames a second, 100 units a second, its place moved every `every` frames.
    fn walk(every: u32) -> Report {
        let mut m = Motion::default();
        for f in 0..60u32 {
            let at = (f / every * every) as f32 / 30.0;
            m.drawn(7, f as f32 / 30.0, Vec3::new(100.0 * at, 0.0, 0.0), 0.0);
        }
        m.take()
    }

    #[test]
    fn an_even_walk_has_no_halts_and_a_stepped_one_has() {
        let even = walk(1);
        assert_eq!((even.halts, even.leaps, even.snaps), (0, 0, 0), "{even:?}");
        assert!(even.steps > 50, "{even:?}");
        let stepped = walk(3);
        assert!(stepped.halts > 15, "{stepped:?}");
    }

    #[test]
    fn a_leap_a_snap_and_a_place_given_are_told_apart() {
        let mut m = Motion::default();
        let mut x = 0.0;
        for f in 0..40u32 {
            x += match f { 20 => 30.0, 30 => 5000.0, _ => 3.0 };
            m.drawn(1, f as f32 / 30.0, Vec3::new(x, 0.0, 0.0), if f < 10 { 3.1 } else { -3.1 });
        }
        let r = m.take();
        assert_eq!((r.leaps, r.placed, r.snaps, r.halts), (1, 1, 0, 0), "{r:?}");
        m.drawn(1, 40.0 / 30.0, Vec3::new(x, 0.0, 0.0), 0.0);
        assert_eq!(m.take().snaps, 1);
    }
}
