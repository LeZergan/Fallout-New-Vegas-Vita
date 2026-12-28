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
}
