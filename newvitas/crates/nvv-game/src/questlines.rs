//! The quest lines at the left of the view: "Quest added" and its kind with the quest's
//! name in large capitals under it, "You have discovered" and a place's, and the objectives
//! behind small squares, as the original has them (its HUD's `QuestReminder`,
//! QuestUpdateManager::SetCustomQuestText and HUDMainMenu::ShowQuestObjective
//! @fnv 0x0077a5b0). Places, times and rules after NVForever's quest_messages.rs, measured on
//! the original's screens (docs/spec-notes/quest-messages.md §4, §5).
//!
//! [`Lines`] is the queue (tested); [`Lines::draw`] puts the one shown on the screen.

use crate::hud::HudArt;
use crate::mainmenu::UNIT;
use nvv_render::ui::{Align, Ui, AMBER};
use std::collections::VecDeque;

/// How long a quest's banner and a list of one objective stand, and one more objective
/// adds; the fade in and out; the name's letters from first to last.
const SHOWN: f32 = 4.0;
const MORE: f32 = 1.5;
const FADE: f32 = 0.25;
const SPELL: f32 = 0.6;
/// The texts start 52 from the left; the label stands on 247, the name on 312; the
/// objectives' first line on 263, each line 38 further down, broken at 570.
const X: f32 = 52.0;
const LABEL_BASE: f32 = 247.0;
const NAME_BASE: f32 = 312.0;
const LIST_BASE: f32 = 263.0;
const LINE: f32 = 38.0;
const WIDTH: f32 = 570.0;
/// A square: its lit part 12 across, from 32 and from 18 over the line its text stands on.
const SQUARE: f32 = 12.0;
const SQUARE_X: f32 = 32.0;
const SQUARE_UP: f32 = 18.0;
const TEXT_FONT: u32 = 7;
const NAME_FONT: u32 = 8;
/// Objectives that stand at once. The first goes when its time is over, the others move up into
/// its room and the next one comes (HUDMainMenu::HandleReminderFade @fnv 0x0077b430).
const STANDING: usize = 3;
/// Entries that may wait.
const MOST: usize = 32;

/// One thing said of the quests.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// "Quest added", "Quest completed", "You have discovered"..., the name, its sound.
    Banner { label: String, name: String, sound: u32 },
    /// An objective of `quest` shown, or completed.
    Objective { quest: u32, index: i32, text: String, done: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Banner { label: String, name: String },
    List { quest: u32, lines: Vec<(i32, String, bool)> },
}

/// The lines waiting, the first of them shown.
#[derive(Debug, Default)]
pub struct Lines {
    waiting: VecDeque<(Entry, u32)>,
    /// Seconds the first has been shown (none: not begun).
    shown: Option<f32>,
}

impl Lines {
    pub fn say(&mut self, said: Said) {
        match said {
            Said::Banner { label, name, sound } => {
                let e = Entry::Banner { label, name };
                if self.waiting.back().is_none_or(|l| l.0 != e) && self.waiting.len() < MOST {
                    self.waiting.push_back((e, sound));
                }
            }
            Said::Objective { quest, index, text, done } => {
                // It joins the last list still waiting, when that is its quest's.
                let begun = self.waiting.len() == 1 && self.shown.is_some();
                if let (false, Some((Entry::List { quest: q, lines }, _))) = (begun, self.waiting.back_mut()) {
                    if *q == quest {
                        match lines.iter_mut().find(|l| l.0 == index) {
                            Some(l) => *l = (index, text, l.2 || done),
                            None => lines.push((index, text, done)),
                        }
                        return;
                    }
                }
                let e = Entry::List { quest, lines: vec![(index, text, done)] };
                if self.waiting.back().is_none_or(|l| l.0 != e) && self.waiting.len() < MOST {
                    self.waiting.push_back((e, crate::uisounds::QUEST_UPDATE));
                }
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Moves the time on while the lines can be seen; the sound of one that comes up.
    pub fn step(&mut self, dt: f32) -> u32 {
        let Some((e, sound)) = self.waiting.front() else { return 0 };
        match self.shown.as_mut() {
            None => {
                self.shown = Some(0.0);
                return *sound;
            }
            Some(t) => *t += dt,
        }
        if self.shown.is_some_and(|t| t >= Self::lasts(e)) {
            self.waiting.pop_front();
            self.shown = None;
        }
        0
    }

    fn lasts(e: &Entry) -> f32 {
        match e {
            Entry::Banner { .. } => SHOWN,
            Entry::List { lines, .. } => Self::over(lines.len().max(1) - 1),
        }
    }

    /// When the `k`th objective of a list is gone, from the list's start.
    fn over(k: usize) -> f32 {
        SHOWN + MORE * k as f32
    }

    /// How strongly the `k`th objective of a list stands `t` into it.
    fn strength(k: usize, t: f32) -> f32 {
        // (Its room is free once the one that leaves it has gone and the others have moved up.)
        let from = k.checked_sub(STANDING).map_or(0.0, |first| Self::over(first) + FADE);
        ((t - from) / FADE).min((Self::over(k) - t) / FADE).clamp(0.0, 1.0)
    }

    /// How much of the `k`th objective's room the ones after it still leave, `t` into the list.
    fn room(k: usize, t: f32) -> f32 {
        1.0 - ((t - Self::over(k)) / FADE).clamp(0.0, 1.0)
    }

    /// What is on the screen, for the log.
    pub fn told(&self) -> Option<String> {
        let (e, _) = self.waiting.front().filter(|_| self.shown.is_some())?;
        Some(match e {
            Entry::Banner { label, name } => format!("{label}: {name}"),
            Entry::List { lines, .. } => lines.iter().map(|l| format!("[{}] {}", if l.2 { "x" } else { " " }, l.1)).collect::<Vec<_>>().join(" | "),
        })
    }

    /// `down`: how far a long corner message reaches into their room; they stand under it.
    pub fn draw(&self, ui: &mut Ui, _art: &HudArt, opacity: f32, down: f32) {
        let (Some((e, _)), Some(t)) = (self.waiting.front(), self.shown) else { return };
        let faded = |k: f32| [AMBER[0], AMBER[1], AMBER[2], k * opacity];
        let a = (t / FADE).min((Self::lasts(e) - t) / FADE).clamp(0.0, 1.0);
        let px = |v: f32| v * UNIT;
        let col = |k: f32| faded(a * k);
        match e {
            Entry::Banner { label, name } => {
                let label = ui.phrase(label);
                ui.text(TEXT_FONT, px(X), px(LABEL_BASE + down) - ui.baseline(TEXT_FONT, UNIT), UNIT, col(1.0), Align::Left, &label);
                // The name comes letter by letter; one too long for the view is set smaller.
                let name = name.to_uppercase();
                let room = 960.0 - px(X) * 2.0;
                let scale = UNIT * (room / ui.measure(NAME_FONT, UNIT, &name).max(1.0)).min(1.0);
                let y = px(NAME_BASE + down) - ui.baseline(NAME_FONT, scale);
                let count = name.chars().count().max(1) as f32;
                if t >= SPELL + FADE {
                    ui.text(NAME_FONT, px(X), y, scale, col(1.0), Align::Left, &name);
                    return;
                }
                let mut x = px(X);
                for (k, c) in name.chars().enumerate() {
                    let c = c.to_string();
                    let k = ((t - SPELL * k as f32 / count) / FADE).clamp(0.0, 1.0);
                    if k > 0.0 {
                        ui.text(NAME_FONT, x, y, scale, col(k), Align::Left, &c);
                    }
                    x += ui.measure(NAME_FONT, scale, &c);
                }
            }
            Entry::List { lines, .. } => {
                let up = ui.baseline(TEXT_FONT, UNIT);
                let mut base = LIST_BASE + down;
                for (k, (_, text, done)) in lines.iter().enumerate() {
                    let (stands, room) = (Self::strength(k, t), Self::room(k, t));
                    if stands <= 0.0 && k >= STANDING && t < Self::over(k) {
                        break;
                    }
                    let col = faded(stands);
                    let text = if *done { ui.phrase(&format!("{{COMPLETED}}: {text}")) } else { text.clone() };
                    let broken = crate::dialogue::wrap(ui, TEXT_FONT, UNIT, px(WIDTH), &text);
                    if stands <= 0.0 {
                        base += LINE * broken.len() as f32 * room;
                        continue;
                    }
                    let (x, y, s, w) = (px(SQUARE_X), px(base - SQUARE_UP), px(SQUARE), px(2.0).max(1.0));
                    if *done {
                        ui.rect(x, y, s, s, col);
                    } else {
                        ui.rect(x, y, s, w, col);
                        ui.rect(x, y + s - w, s, w, col);
                        ui.rect(x, y, w, s, col);
                        ui.rect(x + s - w, y, w, s, col);
                    }
                    for l in broken {
                        ui.text(TEXT_FONT, px(X), px(base) - up, UNIT, col, Align::Left, &l);
                        base += LINE;
                    }
                }
            }
        }
    }
}

/// The name of the known place the player has walked into, low at the left: in over 2 s to
/// the HUD's opacity, out from 4 s over 2 s (HUDMainMenu's Region_Location at 45, 728;
/// SetLocationText @fnv 0x00772aa0, the hold and the fade at 0x01073480, 0x010162c0).
#[derive(Debug, Default)]
pub struct PlaceName(Option<(String, f32)>);

impl PlaceName {
    /// Shows `name`, unless another's is still there.
    pub fn show(&mut self, name: &str) {
        if self.0.is_none() {
            self.0 = Some((name.to_string(), 0.0));
        }
    }

    pub fn step(&mut self, dt: f32) {
        if let Some(n) = self.0.as_mut() {
            n.1 += dt;
            if n.1 >= 6.0 {
                self.0 = None;
            }
        }
    }

    pub fn draw(&self, ui: &mut Ui, opacity: f32) {
        let Some((name, t)) = &self.0 else { return };
        let a = (t / 2.0).min((6.0 - t) / 2.0).clamp(0.0, 1.0) * opacity;
        ui.text(TEXT_FONT, 45.0 * UNIT, 728.0 * UNIT, UNIT, [AMBER[0], AMBER[1], AMBER[2], a], Align::Left, name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn objective(quest: u32, index: i32, done: bool) -> Said {
        Said::Objective { quest, index, text: format!("goal {index}"), done }
    }

    #[test]
    fn a_quests_objectives_stand_together_once_its_banner_is_over() {
        let mut l = Lines::default();
        l.say(Said::Banner { label: "Quest added".into(), name: "Ain't That a Kick".into(), sound: 5 });
        l.say(objective(1, 3, true));
        l.say(objective(1, 5, false));
        assert_eq!(l.step(0.1), 5, "the banner's sound as it comes up");
        assert_eq!(l.told().as_deref(), Some("Quest added: Ain't That a Kick"));
        for _ in 0..50 {
            l.step(0.1);
        }
        assert_eq!(l.told().as_deref(), Some("[x] goal 3 | [ ] goal 5"));
        for _ in 0..80 {
            l.step(0.1);
        }
        assert_eq!(l.told(), None);
    }

    /// A long list goes by in threes: at most three stand, each has its time, none is left out,
    /// and the list ends with its last.
    #[test]
    fn a_long_list_goes_by_three_at_a_time() {
        let n = 7;
        let mut most_seen = [0.0f32; 7];
        let end = SHOWN + MORE * (n - 1) as f32;
        let mut t = 0.0;
        while t < end {
            let standing: Vec<usize> = (0..n).filter(|&k| Lines::strength(k, t) > 0.0).collect();
            assert!(standing.len() <= STANDING, "{standing:?} at {t}");
            // The ones that stand follow each other, and those before them have given their room
            // up by the time the next comes.
            assert!(standing.windows(2).all(|w| w[1] == w[0] + 1), "{standing:?} at {t}");
            if let Some(&last) = standing.last().filter(|&&k| k >= STANDING) {
                assert_eq!(Lines::room(last - STANDING, t), 0.0, "at {t}");
            }
            for (k, m) in most_seen.iter_mut().enumerate() {
                *m = m.max(Lines::strength(k, t));
            }
            t += 0.05;
        }
        assert!(most_seen.iter().all(|m| *m == 1.0), "{most_seen:?}");
        assert!((0..n).all(|k| Lines::strength(k, end) == 0.0));
        // One objective alone stands its whole time, as before.
        assert_eq!((Lines::over(0), Lines::strength(0, SHOWN / 2.0)), (SHOWN, 1.0));
    }

    #[test]
    fn an_objective_done_while_it_waits_is_said_once() {
        let mut l = Lines::default();
        l.say(objective(1, 3, false));
        l.say(objective(1, 3, true));
        assert_eq!(l.waiting.len(), 1);
        l.step(0.0);
        assert_eq!(l.told().as_deref(), Some("[x] goal 3"));
        // Once shown, the next waits for a list of its own; another quest's always does.
        l.say(objective(1, 4, false));
        l.say(objective(2, 1, false));
        assert_eq!(l.waiting.len(), 3);
    }
}
