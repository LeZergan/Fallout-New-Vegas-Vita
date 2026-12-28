// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! How large the world is drawn where the graphics chip cannot keep up: at the screen's own size
//! wherever it can, a few hundredths less each way where it cannot, and only for as long. The
//! interface is as sharp as ever. Jacobstown's forest took the chip 36 ms a frame and the Lucky
//! 38's Securitron vault 35, of which more than a third was pixels (the Vita, 2026-12-28), with
//! the processor done in 23: the game's own things need not go for that ([`crate::quality`]).
//!
//! It goes by the chip alone. Pictures wait their turn at the screen: one that was ready late,
//! but not too late, is the sign that comes before any frame is lost ([`Seen::behind`]).

/// What was seen of the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Refreshes of the screen between the moment its turn came and the picture being ready: 0
    /// with half a frame or more to spare, 2 and more when it missed its turn.
    pub behind: u32,
    /// It came late with the processor long done and waiting for the chip.
    pub late: bool,
}

/// The sizes, each way, from the screen's own down.
pub const SIZES: [f32; 6] = [1.0, 896.0 / 960.0, 864.0 / 960.0, 832.0 / 960.0, 800.0 / 960.0, 768.0 / 960.0];
/// Frames until a step down shows in what is seen: the pictures under way, and those that catch up.
const SETTLE: u32 = 12;
const SETTLE_LATE: u32 = 5;
/// Frames without a sign before a step up, at first and at most: each step up that was one too
/// many doubles it.
const PATIENCE: u32 = 60;
const MOST_PATIENCE: u32 = 1920;
/// A step up is one too many when a sign comes in so many frames.
const TRIED: u32 = 90;

#[derive(Debug)]
pub struct Share {
    at: usize,
    /// Frames until the next sign counts.
    settle: u32,
    calm: u32,
    patience: u32,
    /// Frames since the last step up.
    since_up: u32,
}

impl Default for Share {
    fn default() -> Self {
        Share { at: 0, settle: 0, calm: 0, patience: PATIENCE, since_up: u32::MAX }
    }
}

impl Share {
    /// The share of the screen's size each way.
    pub fn size(&self) -> f32 {
        SIZES[self.at]
    }

    /// Whether it can go no lower.
    pub fn least(&self) -> bool {
        self.at + 1 == SIZES.len()
    }

    /// Another place, behind a loading picture: at the screen's own size, or where the last look at it was.
    pub fn moved(&mut self) {
        *self = Share { settle: SETTLE, ..Share::default() };
    }

    /// One frame of play. True when the size changes.
    pub fn frame(&mut self, seen: Seen) -> bool {
        self.since_up = self.since_up.saturating_add(1);
        self.settle = self.settle.saturating_sub(1);
        if seen.behind == 0 && !seen.late {
            self.calm += 1;
            if self.at > 0 && self.calm >= self.patience {
                (self.at, self.calm, self.since_up) = (self.at - 1, 0, 0);
                return true;
            }
            return false;
        }
        self.calm = 0;
        if self.settle > 0 || self.least() {
            return false;
        }
        if self.since_up <= TRIED {
            self.patience = (self.patience * 2).min(MOST_PATIENCE);
        }
        self.since_up = u32::MAX;
        self.settle = if seen.late { SETTLE_LATE } else { SETTLE };
        self.at += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chip and the screen: pictures that take it `whole` ms at the screen's own size, `pixels` of them the
    /// pixels', shown every other refresh. What is seen of each, and how many missed their turn.
    struct Chip {
        whole: f32,
        pixels: f32,
        /// How far ahead of its turn the last picture was ready, ms.
        ahead: f32,
    }

    const TURN: f32 = 33.37;

    impl Chip {
        fn frame(&mut self, size: f32) -> Seen {
            // Two pictures wait at the most.
            self.ahead = (self.ahead + TURN - (self.whole - self.pixels * (1.0 - size * size))).min(TURN);
            let behind = if self.ahead >= TURN * 0.5 { 0 } else if self.ahead >= 0.0 { 1 } else { 2 };
            if behind == 2 {
                self.ahead += TURN * 0.5;
            }
            Seen { behind, late: behind == 2 }
        }
    }

    fn play(s: &mut Share, c: &mut Chip, seconds: u32) -> (u32, u32) {
        (0..seconds * 30).fold((0, 0), |(late, steps), _| {
            let seen = c.frame(s.size());
            (late + seen.late as u32, steps + s.frame(seen) as u32)
        })
    }

    #[test]
    fn what_the_chip_can_do_is_drawn_whole() {
        let (mut s, mut c) = (Share::default(), Chip { whole: 32.5, pixels: 15.0, ahead: TURN });
        assert_eq!((play(&mut s, &mut c, 600), s.size()), ((0, 0), 1.0));
    }

    #[test]
    fn a_place_a_little_too_heavy_never_misses_its_turn_and_stays_as_large_as_it_can() {
        let (mut s, mut c) = (Share::default(), Chip { whole: 36.4, pixels: 16.0, ahead: TURN });
        let (late, _) = play(&mut s, &mut c, 10);
        assert!(late <= 1, "{late}");
        assert!((0.86..0.94).contains(&s.size()), "{}", s.size());
        // Ten minutes there: tried larger ever more seldom, and never late for it.
        let (late, steps) = play(&mut s, &mut c, 600);
        assert_eq!(late, 0);
        assert!(steps < 60, "{steps}");
        // Somewhere light again: as large as the screen in a few seconds.
        s.moved();
        c.whole = 25.0;
        play(&mut s, &mut c, 1);
        assert_eq!(s.size(), 1.0);
    }

    #[test]
    fn far_too_much_is_brought_down_within_a_second_and_no_further_than_it_goes() {
        let (mut s, mut c) = (Share::default(), Chip { whole: 45.0, pixels: 20.0, ahead: TURN });
        play(&mut s, &mut c, 2);
        assert!(s.least());
        play(&mut s, &mut c, 20);
        assert_eq!(s.size(), *SIZES.last().unwrap());
        // The way back up, with nothing in it: a step every two seconds.
        c.whole = 20.0;
        play(&mut s, &mut c, 40);
        assert_eq!(s.size(), 1.0);
    }
}
