// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! What the Quality setting asks for, on the Vita's own system and under GameOS.
//!
//! GameOS gives the game some 100 MiB more memory and an eighth more of the processor; the GPU
//! runs as fast as before. So its settings spend memory: larger textures (`nvv_cooked::fine`),
//! people's first, the world's only when asked for (they fill the screen, and what the GPU has
//! to spare for them is not measured), and a little of the
//! processor: small objects farther off and one more shadow. Nothing that costs the GPU more
//! for every pixel is in here. What is drawn still gives way where frames come late
//! (`quality.rs`), whatever is chosen.

const MIB: usize = 1 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// The best the system the game runs on has room for.
    #[default]
    Auto,
    /// The plain textures, on either system.
    Standard,
    High,
}

pub const CHOICES: [(&str, Choice); 3] = [("Auto", Choice::Auto), ("Standard", Choice::Standard), ("High", Choice::High)];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detail {
    /// How many times doubled people's textures are read at, and the world's.
    pub people: u8,
    pub world: u8,
    /// The GPU's memory textures may take.
    pub textures: usize,
    /// How much farther small objects are drawn.
    pub small: f32,
    /// Shadows of people outdoors, over the usual two.
    pub shadows: usize,
}

/// The textures' share before there was a choice: 38 MiB, so that with some 38 MiB of the
/// world's and people's shapes and the screen's own pictures they stay inside the Vita's 95 MiB
/// of video memory. Under GameOS there are 16 MiB more of it.
const PLAIN: Detail = Detail { people: 0, world: 0, textures: 38 * MIB, small: 1.0, shadows: 0 };
const PLAIN_GAMEOS: Detail = Detail { textures: 52 * MIB, ..PLAIN };

/// What `choice` means here. The memory: a console under GameOS had 67 MiB of the GPU's share
/// of main memory unused in play, one on its own system 23 (the user's logs, 2026-12-24).
pub fn detail(choice: Choice, gameos: bool) -> Detail {
    match (gameos, choice) {
        (false, Choice::Auto | Choice::Standard) => PLAIN,
        (false, Choice::High) => Detail { people: 1, textures: 48 * MIB, ..PLAIN },
        (true, Choice::Standard) => PLAIN_GAMEOS,
        (true, Choice::Auto) => Detail { people: 1, textures: 76 * MIB, small: 1.15, ..PLAIN_GAMEOS },
        (true, Choice::High) => Detail { people: 2, world: 1, textures: 100 * MIB, small: 1.3, shadows: 1 },
    }
}

impl Detail {
    /// What is over the usual view distance and shadows goes first where frames come late:
    /// `at` is `Quality::at`, all of it at 1 and none two steps down.
    pub fn extra(&self, at: f32) -> (f32, usize) {
        let k = ((at - 0.5) * 2.0).clamp(0.0, 1.0);
        (1.0 + (self.small - 1.0) * k, if at >= 1.0 { self.shadows } else { 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extra_goes_first_where_frames_come_late() {
        let d = detail(Choice::High, true);
        assert_eq!((d.extra(1.0), d.extra(0.5), d.extra(0.0)), ((1.3, 1), (1.0, 0), (1.0, 0)));
        assert!(d.extra(0.75).0 < 1.16 && d.extra(0.75).1 == 0);
        assert_eq!(detail(Choice::Auto, false).extra(1.0), (1.0, 0));
    }

    #[test]
    fn as_before_unless_asked_for() {
        assert_eq!(detail(Choice::Auto, false), detail(Choice::Standard, false));
        assert_eq!((detail(Choice::Auto, false).textures, detail(Choice::Standard, true).textures), (38 << 20, 52 << 20));
        assert_eq!((detail(Choice::Standard, true).people, detail(Choice::Standard, true).small), (0, 1.0));
    }

    #[test]
    fn each_step_up_takes_no_less_and_gameos_no_less_than_the_plain_system() {
        let least = |a: Detail, b: Detail| a.people <= b.people && a.world <= b.world && a.textures <= b.textures && a.small <= b.small && a.shadows <= b.shadows;
        for on in [false, true] {
            assert!(least(detail(Choice::Standard, on), detail(Choice::Auto, on)) && least(detail(Choice::Auto, on), detail(Choice::High, on)));
        }
        for (_, c) in CHOICES {
            assert!(least(detail(c, false), detail(c, true)));
        }
    }
}
