// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Each frame's share of time. The display shows a picture every two refreshes though the processor began one frame 41 ms
//! after the last and the next one 25 ms after it: with those times everything that moves went unevenly in pictures that
//! came evenly. So a frame gets the time its picture is shown, and what the clock has more or less is given over the next.

/// The time a picture is shown.
const PICTURE: f32 = 1.0 / 30.0;
/// What is still owed is given at this rate a frame, at most so much of it.
const RATE: f32 = 0.15;
const MOST: f32 = 0.006;
/// Owed more than this (a load, a hold-up): begun anew with the time it took.
const LOST: f32 = 0.05;

#[derive(Default)]
pub struct Share {
    owed: f32,
}

impl Share {
    /// The time the frame begun `interval` seconds after the last one is given.
    pub fn step(&mut self, interval: f32) -> f32 {
        self.owed += interval - PICTURE;
        if self.owed.abs() > LOST {
            self.owed = 0.0;
            return interval.min(0.1);
        }
        let give = (self.owed * RATE).clamp(-MOST, MOST);
        self.owed -= give;
        PICTURE + give
    }
}

/// A picture is taken up at the refresh `now`, the one before it was at `last`, and this one's turn was `turn`: how many
/// refreshes late it is, and the next one's turn. A picture that comes two refreshes after the last is in time whatever was
/// thought: the display may make up for a late one or go on a refresh later, evenly. (Every picture of a whole minute was
/// called late there, and one more waited its turn for nothing: the Strip by night, the Vita, 2026-12-28.)
pub fn turn(now: u32, last: u32, turn: u32) -> (u32, u32) {
    let late = now.wrapping_sub(turn);
    // (A stand still, a load: begun anew. Sooner than its turn: a number past all.)
    let late = if late > 20 { 0 } else { late.min(now.wrapping_sub(last).saturating_sub(2)) };
    let next = if late == 0 { now.wrapping_add(2) } else { turn.wrapping_add(2) };
    // Shown at the next refresh at the soonest.
    (late, if next.wrapping_sub(now) as i32 >= 1 { next } else { now.wrapping_add(1) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uneven_frames_move_evenly_and_no_time_is_lost() {
        // The refresh of the Vita, one long frame in ten, made up for by the next.
        let (mut s, mut clock, mut given) = (Share::default(), 0.0f64, 0.0f64);
        for k in 0..3000 {
            let interval = 1.0 / 29.97 + match k % 10 { 4 => 0.009, 5 => -0.009, _ => 0.0 };
            let dt = s.step(interval);
            assert!((dt - PICTURE).abs() < 0.0016, "{dt}");
            clock += interval as f64;
            given += dt as f64;
        }
        assert!((clock - given).abs() < 0.011, "{clock} {given}");
        // A long fight at 27 a second runs no slower than the clock.
        let (mut s, mut given) = (Share::default(), 0.0);
        (0..270).for_each(|_| given += s.step(1.0 / 27.0));
        assert!((given - 10.0).abs() < 0.03, "{given}");
    }

    #[test]
    fn a_hold_up_is_taken_at_once() {
        let mut s = Share::default();
        assert_eq!((s.step(2.0), s.step(PICTURE)), (0.1, PICTURE));
        assert_eq!(s.step(0.09), 0.09);
    }

    /// The lateness of each picture taken up at these refreshes.
    fn late(at: &[u32]) -> Vec<u32> {
        let (mut last, mut next) = (at[0].wrapping_sub(2), at[0]);
        at.iter()
            .map(|&now| {
                let (late, then) = turn(now, last, next);
                (last, next) = (now, then);
                late
            })
            .collect()
    }

    #[test]
    fn a_picture_is_late_once() {
        // In time; one a refresh late and made up for; one a refresh late, and the display goes on from there.
        assert_eq!(late(&[10, 12, 14, 16]), [0, 0, 0, 0]);
        assert_eq!(late(&[10, 12, 15, 16, 18, 20]), [0, 0, 1, 0, 0, 0]);
        assert_eq!(late(&[10, 12, 15, 17, 19, 21]), [0, 0, 1, 0, 0, 0]);
        // Each a refresh late: a game at 20 pictures a second.
        assert_eq!(late(&[10, 13, 16, 19, 22]), [0, 1, 1, 1, 1]);
        // A load, and the count of refreshes going round.
        assert_eq!(late(&[10, 12, 90, 92]), [0, 0, 0, 0]);
        assert_eq!(late(&[u32::MAX - 1, 0, 3, 5]), [0, 0, 1, 0]);
    }
}
