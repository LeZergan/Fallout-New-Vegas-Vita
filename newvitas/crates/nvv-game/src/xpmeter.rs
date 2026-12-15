//! The HUD's XP meter (`XPMeter` of `menus\main\hud_main_menu.xml`), as NVForever's
//! engine/nvf-play/src/xp_meter.rs draws it (docs/spec-notes/experience.md §4): when the
//! player earns experience, a bracket at the right just above the action points with the
//! player's level at its left end, the next level at its right end, a pointer over its
//! ticks at how far the player has come between the two, and "+n" over "XP" under its right
//! end. When the next level is earned, the bar's filled pointer plays `UILevelUpText`,
//! "LEVEL UP" (`sLevelUp`) stands alone after the meter fades, and the level-up menu may
//! open [`LEVEL_UP_DELAY`] seconds after the sound. Every gain plays
//! `UIPopUpExperienceUp`. Not shown at the level cap.
//!
//! [`Meter`] is the model (tested); [`Meter::draw`] puts it on the screen.

use crate::hud::HudArt;
use crate::mainmenu::UNIT;
use nvv_render::ui::{Align, Ui, AMBER};

/// `UIPopUpExperienceUp` (FalloutNV.esm SOUN 0002D062): every gain [NVForever xp_meter.rs].
pub const GAIN_SOUND: u32 = 0x0002_D062;
/// `UILevelUpText` (SOUN 0006EC01): the filled bar [NVForever xp_meter.rs LEVEL_UP_SOUND].
pub const LEVEL_UP_SOUND: u32 = 0x0006_EC01;

// ---- the menu file's numbers [NVForever xp_meter.rs: hud_main_menu.xml `XPMeter`] ------

/// The bracket picture (`glow_xp_bar_over.dds`) is 512 x 256; its drawn part 368 x 130.
const BRACKET: (f32, f32) = (512.0, 256.0);
const PIECE: (f32, f32) = (368.0, 130.0);
/// The pointer (`glow_xp_bar_pointer.dds`), 64 square, from x 55 (nothing towards the next
/// level) to 270 (all of it), its tip on the ticks' tops.
const POINTER: f32 = 64.0;
const POINTER_X: (f32, f32) = (55.0, 270.0);
const POINTER_Y: f32 = 46.0 - 39.0;
/// The texts: the level ending at 70 and the next starting at 315 on line 49 (font 1);
/// "+n" ending at 315 on line 118 (font 8); "XP" ending at 350 on line 103 (font 7);
/// "LEVEL UP" ending at 360 on line 102 (font 8).
const LAST_LEVEL_END: f32 = 70.0;
const NEXT_LEVEL_X: f32 = 315.0;
const LEVEL_BASE: f32 = 49.0;
const AMOUNT_END: f32 = 315.0;
const AMOUNT_BASE: f32 = 118.0;
const LABEL_END: f32 = 350.0;
const LABEL_BASE: f32 = 103.0;
const LEVEL_UP_END: f32 = 360.0;
const LEVEL_UP_BASE: f32 = AMOUNT_BASE - 16.0;
const LEVEL_FONT: u32 = 1;
const LABEL_FONT: u32 = 7;
const AMOUNT_FONT: u32 = 8;
/// The upright 52 in from the view's right edge, the bracket's bottom 182 over its bottom.
const MARGIN_X: f32 = 52.0;
const BOTTOM: f32 = 182.0;

// ---- timing [NVForever xp_meter.rs, observed on the original] ---------------------------

/// About 2 s in, 2 s full (the pointer moving), 2 s out.
const FADE: f32 = 2.0;
const SLIDE: f32 = 2.0;
const METER_SECONDS: f32 = FADE + FADE + FADE;
/// "LEVEL UP" alone 1.2 s after the meter is gone: up in 0.34 s, 1.3 s full, down.
const LEVEL_UP_START: f32 = METER_SECONDS + 1.2;
const LEVEL_UP_FADE: f32 = 0.34;
const LEVEL_UP_HOLD: f32 = 1.3;
const LEVEL_UP_SECONDS: f32 = 2.0 * LEVEL_UP_FADE + LEVEL_UP_HOLD;
/// From the level-up sound to the level-up menu, seconds while the HUD is up.
pub const LEVEL_UP_DELAY: f32 = 5.35;

/// The player's experience as the meter reads it (fnv_game::experience::Standing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Standing {
    pub xp: f64,
    pub level: i32,
    /// The level cap.
    pub max: i32,
    /// The totals this level and the next need.
    pub this: f64,
    pub next: f64,
}

impl Standing {
    pub fn at_max(&self) -> bool {
        self.level >= self.max
    }

    fn fraction_of(&self, xp: f64) -> f32 {
        if self.next <= self.this {
            return 1.0;
        }
        ((xp - self.this) / (self.next - self.this)).clamp(0.0, 1.0) as f32
    }

    pub fn fraction(&self) -> f32 {
        self.fraction_of(self.xp)
    }

    /// The experience for the next level is there, under the cap.
    pub fn due(&self) -> bool {
        !self.at_max() && self.xp >= self.next
    }
}

/// What the meter shows.
#[derive(Clone, Debug, PartialEq)]
struct Show {
    level: i32,
    /// The experience gained since it came up.
    amount: f64,
    /// The pointer goes from `from` to `to`, 0 to 1 between the two levels.
    from: f32,
    to: f32,
    level_up: bool,
    /// Seconds since it came up, and since the last gain.
    age: f32,
    since_gain: f32,
}

/// What happened in a step: the sounds to play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    pub gain: bool,
    pub level_up: bool,
    /// "LEVEL UP" came up (for the log).
    pub level_up_word: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meter {
    /// The experience and level seen last (None before the first reading: a loaded game
    /// shows nothing).
    seen: Option<(f64, i32)>,
    show: Option<Show>,
    level_up_shown: bool,
    /// Seconds since the level-up sound, and the level it was for.
    since_sound: Option<(f32, i32)>,
}

impl Meter {
    /// A new game or a loaded one: nothing shows, the next reading is the first.
    pub fn reset(&mut self) {
        *self = Meter::default();
    }

    /// Reads the player's standing; `dt` passes only while the HUD is up (`hud_up`): the
    /// meter and the wait for the menu stand still under menus and conversations.
    pub fn step(&mut self, now: &Standing, dt: f32, hud_up: bool) -> Heard {
        let mut heard = Heard { gain: self.observe(now), ..Heard::default() };
        if self.since_sound.is_some_and(|(_, level)| level != now.level) || !now.due() {
            self.since_sound = None;
        }
        if !hud_up {
            return heard;
        }
        if let Some(s) = &mut self.show {
            s.age += dt;
            s.since_gain += dt;
            let end = if s.level_up { LEVEL_UP_START + LEVEL_UP_SECONDS } else { METER_SECONDS };
            if s.since_gain >= end {
                self.show = None;
            }
        }
        if self.level_up_word() && !self.level_up_shown {
            self.level_up_shown = true;
            heard.level_up_word = true;
        }
        let ready = self.filled() || self.show.is_none();
        match &mut self.since_sound {
            Some((t, _)) => *t += dt,
            // The sound once the pointer fills, or at once with no bar up (a second level
            // earned together, a game loaded with one due).
            None if now.due() && ready => {
                self.since_sound = Some((0.0, now.level));
                heard.level_up = true;
            }
            None => {}
        }
        heard
    }

    /// Compares the standing with what was seen last: true when experience was gained
    /// and the meter shows it.
    fn observe(&mut self, now: &Standing) -> bool {
        let Some((xp, level)) = self.seen.replace((now.xp, now.level)) else { return false };
        if now.xp <= xp {
            if now.level != level {
                self.show = None;
            }
            return false;
        }
        let amount = now.xp - xp;
        if now.at_max() {
            self.show = None;
            return false;
        }
        let level_up = now.due();
        let pointer = self.pointer();
        match &mut self.show {
            Some(s) if s.level == now.level => {
                // On from where the pointer is, back to full strength if it was fading.
                s.from = pointer;
                s.amount += amount;
                s.to = now.fraction();
                s.level_up = level_up;
                s.since_gain = 0.0;
                s.age = s.age.min(FADE);
            }
            _ => {
                let from = if level != now.level { 0.0 } else { now.fraction_of(xp) };
                self.show = Some(Show { level: now.level, amount, from, to: now.fraction(), level_up, age: 0.0, since_gain: 0.0 });
                self.level_up_shown = false;
            }
        }
        true
    }

    /// The level-up menu may open: the sound played [`LEVEL_UP_DELAY`] seconds ago.
    pub fn menu_ready(&self) -> bool {
        self.since_sound.is_some_and(|(t, _)| t >= LEVEL_UP_DELAY)
    }

    pub fn showing(&self) -> bool {
        self.show.is_some()
    }

    /// The pointer's place, 0 to 1: it glides only at full strength.
    fn pointer(&self) -> f32 {
        self.show.as_ref().map_or(0.0, |s| {
            let t = ((s.since_gain - FADE) / SLIDE).clamp(0.0, 1.0);
            s.from + (s.to - s.from) * t
        })
    }

    fn filled(&self) -> bool {
        self.show.as_ref().is_some_and(|s| s.level_up && s.since_gain >= FADE + SLIDE)
    }

    fn level_up_word(&self) -> bool {
        self.show.as_ref().is_some_and(|s| s.level_up && s.since_gain >= LEVEL_UP_START)
    }

    /// How strong it is drawn, 0 to 1.
    fn strength(&self) -> f32 {
        self.show.as_ref().map_or(0.0, |s| {
            if self.level_up_word() {
                let age = s.since_gain - LEVEL_UP_START;
                (age / LEVEL_UP_FADE).min((LEVEL_UP_SECONDS - age) / LEVEL_UP_FADE).clamp(0.0, 1.0)
            } else {
                (s.age / FADE).min((METER_SECONDS - s.since_gain) / FADE).clamp(0.0, 1.0)
            }
        })
    }

    /// Draws it in the HUD's place (`alpha`: the HUD's own).
    pub fn draw(&self, ui: &mut Ui, art: &HudArt, alpha: f32) {
        let Some(s) = &self.show else { return };
        let a = alpha * self.strength();
        if a <= 0.0 {
            return;
        }
        let col = [AMBER[0], AMBER[1], AMBER[2], a];
        let view_w = 960.0 / UNIT;
        let (left, top) = (view_w - MARGIN_X - PIECE.0, 960.0 - BOTTOM - PIECE.1);
        let at = |x: f32, y: f32| ((left + x) * UNIT, (top + y) * UNIT);
        let text = |ui: &mut Ui, font: u32, x: f32, base: f32, align: Align, t: &str| {
            let (px, py) = at(x, base);
            ui.text(font, px, py - ui.baseline(font, UNIT), UNIT, col, align, t);
        };
        if self.level_up_word() {
            let word = ui.own("LEVEL UP");
            text(ui, AMOUNT_FONT, LEVEL_UP_END, LEVEL_UP_BASE, Align::Right, &word);
            return;
        }
        let (bx, by) = at(0.0, 0.0);
        match art.xp_bracket {
            Some(t) => ui.image(t, bx, by, BRACKET.0 * UNIT, BRACKET.1 * UNIT, [0.0, 0.0, 1.0, 1.0], col),
            None => {
                let (lx, ly) = at(7.0, 66.0);
                ui.rect(lx, ly, 360.0 * UNIT, 4.0 * UNIT, col);
                let (ux, uy) = at(364.0, 7.0);
                ui.rect(ux, uy, 4.0 * UNIT, 122.0 * UNIT, col);
            }
        }
        let px = POINTER_X.0 + (POINTER_X.1 - POINTER_X.0) * self.pointer();
        let (qx, qy) = at(px, POINTER_Y);
        match art.xp_pointer {
            Some(t) => ui.image(t, qx, qy, POINTER * UNIT, POINTER * UNIT, [0.0, 0.0, 1.0, 1.0], col),
            None => ui.rect(qx + 24.0 * UNIT, qy + 29.0 * UNIT, 16.0 * UNIT, 10.0 * UNIT, col),
        }
        text(ui, LEVEL_FONT, LAST_LEVEL_END, LEVEL_BASE, Align::Right, &s.level.to_string());
        text(ui, LEVEL_FONT, NEXT_LEVEL_X, LEVEL_BASE, Align::Left, &(s.level + 1).to_string());
        text(ui, AMOUNT_FONT, AMOUNT_END, AMOUNT_BASE, Align::Right, &format!("+{}", s.amount.round() as i64));
        let xp = ui.own("XP");
        text(ui, LABEL_FONT, LABEL_END, LABEL_BASE, Align::Right, &xp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(xp: f64, level: i32) -> Standing {
        Standing { xp, level, max: 30, this: 100.0 * (level - 1) as f64, next: 100.0 * level as f64 }
    }

    fn run(m: &mut Meter, s: &Standing, seconds: f32) -> Heard {
        let mut all = Heard::default();
        let mut t = 0.0;
        while t < seconds {
            let h = m.step(s, 0.05, true);
            all.gain |= h.gain;
            all.level_up |= h.level_up;
            all.level_up_word |= h.level_up_word;
            t += 0.05;
        }
        all
    }

    #[test]
    fn the_first_reading_shows_nothing() {
        let mut m = Meter::default();
        assert_eq!(m.step(&at(150.0, 2), 0.1, true), Heard::default());
        assert!(!m.showing());
    }

    #[test]
    fn a_gain_shows_the_meter_for_six_seconds_and_plays_once() {
        let mut m = Meter::default();
        m.step(&at(110.0, 2), 0.1, true);
        let h = m.step(&at(135.0, 2), 0.1, true);
        assert!(h.gain && !h.level_up);
        assert!(m.showing());
        assert!((m.strength() - 0.05).abs() < 0.01);
        let h = run(&mut m, &at(135.0, 2), 3.0);
        assert!(!h.gain);
        assert_eq!(m.strength(), 1.0);
        run(&mut m, &at(135.0, 2), 3.1);
        assert!(!m.showing());
    }

    #[test]
    fn the_pointer_glides_from_the_old_place_to_the_new() {
        let mut m = Meter::default();
        m.step(&at(110.0, 2), 0.0, true);
        m.step(&at(150.0, 2), 0.0, true);
        assert!((m.pointer() - 0.1).abs() < 1e-4);
        run(&mut m, &at(150.0, 2), 4.05);
        assert!((m.pointer() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn gains_add_up_while_it_shows() {
        let mut m = Meter::default();
        m.step(&at(110.0, 2), 0.0, true);
        m.step(&at(120.0, 2), 0.0, true);
        run(&mut m, &at(120.0, 2), 5.0);
        m.step(&at(150.0, 2), 0.0, true);
        assert_eq!(m.show.as_ref().map(|s| s.amount.round() as i64), Some(40));
        assert_eq!(m.strength(), 1.0);
    }

    #[test]
    fn nothing_at_the_cap_or_when_experience_falls() {
        let mut m = Meter::default();
        let capped = Standing { max: 2, ..at(110.0, 2) };
        m.step(&capped, 0.0, true);
        assert!(!m.step(&Standing { xp: 150.0, ..capped }, 0.0, true).gain);
        let mut m = Meter::default();
        m.step(&at(150.0, 2), 0.0, true);
        assert!(!m.step(&at(120.0, 2), 0.0, true).gain);
        assert!(!m.showing());
    }

    #[test]
    fn a_level_earned_fills_the_bar_then_level_up_then_the_menu() {
        let mut m = Meter::default();
        m.step(&at(180.0, 2), 0.0, true);
        let due = at(210.0, 2);
        assert!(m.step(&due, 0.0, true).gain);
        // The sound when the pointer fills, at 4 s.
        assert!(!run(&mut m, &due, 3.9).level_up);
        assert!(run(&mut m, &due, 0.2).level_up);
        assert!(!m.menu_ready());
        // "LEVEL UP" alone from 7.2 s.
        assert!(run(&mut m, &due, 3.2).level_up_word);
        run(&mut m, &due, 2.5);
        assert!(m.menu_ready());
        // The level taken: no menu until the next sound.
        m.step(&at(210.0, 3), 0.0, true);
        assert!(!m.menu_ready());
    }

    #[test]
    fn a_due_level_with_no_bar_up_sounds_at_once_and_waits_only_with_the_hud() {
        let mut m = Meter::default();
        let due = at(210.0, 2);
        assert!(m.step(&due, 0.0, true).level_up);
        assert!(!m.step(&due, 0.0, true).level_up);
        for _ in 0..200 {
            m.step(&due, 0.05, false);
        }
        assert!(!m.menu_ready());
        run(&mut m, &due, 5.4);
        assert!(m.menu_ready());
    }
}
