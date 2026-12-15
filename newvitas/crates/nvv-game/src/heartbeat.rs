//! The heartbeat at low health, as the original's PlayerCharacter::DamageModActorValue
//! (@fnv 0x0093b7a0): when the player's health changes, a health share at or under
//! `fPlayerHealthHeartbeatSlow` (and over `fPlayerHealthHeartbeatFast`) starts the slow
//! loop `UIHealthHeartbeatALP` if it came from over the slow share or from under the fast
//! one; crossing down under the fast share starts the fast loop `UIHealthHeartbeatBLP`; a
//! share over the slow one, or none (dead), fades the loop out over a second
//! (`FadeOutAndRelease(1000)`).
//!
//! The two shares are exe settings no master sets; [`SLOW`] and [`FAST`] stand in for
//! them [hypothesis: Fallout 3's GECK defaults, 0.25 and 0.15].

/// `fPlayerHealthHeartbeatSlow` when the load order lacks it (module notes).
pub const SLOW: f32 = 0.25;
/// `fPlayerHealthHeartbeatFast` when the load order lacks it (module notes).
pub const FAST: f32 = 0.15;
/// The fade out, seconds [the decomp's `FadeOutAndRelease(1000)`].
pub const FADE_SECONDS: f32 = 1.0;

/// Which loop beats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beat {
    Slow,
    Fast,
}

/// What a change of the health share does to the heartbeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Keep,
    Start(Beat),
    FadeOut,
}

/// The decomp's test, from the share before (`old`) to the share now (`new`).
pub fn change(old: f32, new: f32, slow: f32, fast: f32) -> Change {
    if new <= 0.0 || new > slow {
        Change::FadeOut
    } else if new > fast && (old <= fast || old > slow) {
        Change::Start(Beat::Slow)
    } else if old > fast && new <= fast {
        Change::Start(Beat::Fast)
    } else {
        Change::Keep
    }
}

/// The heartbeat's state between frames: the share last seen, the loop wanted, the
/// mixer's sound and its fade.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heartbeat {
    last: Option<f32>,
    pub want: Option<Beat>,
    pub playing: Option<u32>,
    /// Seconds of fade left while fading out.
    pub fading: Option<f32>,
}

impl Heartbeat {
    /// The health share now; what to do with the sound: Some(true) to stop the playing loop
    /// and start `want`'s, Some(false) to begin the fade. The first reading (a game loaded)
    /// only notes the share: the original acts on changes of health.
    pub fn health(&mut self, share: f32, slow: f32, fast: f32) -> Option<bool> {
        let old = self.last.replace(share)?;
        if (old - share).abs() < 1e-6 {
            return None;
        }
        match change(old, share, slow, fast) {
            Change::Keep => None,
            Change::Start(b) => {
                self.want = Some(b);
                self.fading = None;
                Some(true)
            }
            Change::FadeOut => {
                self.want = None;
                if self.playing.is_some() && self.fading.is_none() {
                    self.fading = Some(FADE_SECONDS);
                    Some(false)
                } else {
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decomp_rule() {
        assert_eq!(change(1.0, 0.2, SLOW, FAST), Change::Start(Beat::Slow));
        assert_eq!(change(0.2, 0.18, SLOW, FAST), Change::Keep);
        assert_eq!(change(0.2, 0.1, SLOW, FAST), Change::Start(Beat::Fast));
        assert_eq!(change(0.1, 0.05, SLOW, FAST), Change::Keep);
        // Healed from under the fast share to between: the slow one again.
        assert_eq!(change(0.1, 0.2, SLOW, FAST), Change::Start(Beat::Slow));
        assert_eq!(change(0.2, 0.5, SLOW, FAST), Change::FadeOut);
        assert_eq!(change(0.1, 0.0, SLOW, FAST), Change::FadeOut);
        // Straight from whole to under the fast share: the fast one.
        assert_eq!(change(1.0, 0.1, SLOW, FAST), Change::Start(Beat::Fast));
    }

    #[test]
    fn state_starts_and_fades() {
        let mut h = Heartbeat::default();
        assert_eq!(h.health(1.0, SLOW, FAST), None);
        assert_eq!(h.health(0.2, SLOW, FAST), Some(true));
        assert_eq!(h.want, Some(Beat::Slow));
        h.playing = Some(7);
        assert_eq!(h.health(0.2, SLOW, FAST), None);
        assert_eq!(h.health(0.6, SLOW, FAST), Some(false));
        assert_eq!(h.fading, Some(FADE_SECONDS));
        assert_eq!(h.want, None);
    }
}
