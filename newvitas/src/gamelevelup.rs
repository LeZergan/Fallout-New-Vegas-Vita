// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The level-up menu's state over NVForever's rules (`fnv_game::levelup`, docs
//! spec-notes/levelup.md): the skills page, then at every other level the perks page.
//!
//! - Going on to the perks writes the skill points into the game first, so a perk asking
//!   for a skill sees the points just given; going back takes them out again.
//! - A perk may open a menu of its own as it is gained (Intense Training: its quest stage
//!   calls AddSPECIALPoints, the attributes page). That menu takes this one's place and is
//!   left open when the level is done.

use crate::gamewords::{counted, word};
use fnv_game::game::menus;
use fnv_game::levelup::{self, PerkSheet, SkillSheet};
use fnv_game::Game;

/// A perk as the menu lists it.
pub struct PerkRow {
    /// Its name as the records have it (the cooked picture's key).
    pub name: String,
    /// Its name with the rank it would reach, when the player has one already.
    pub label: String,
    /// Its requirements, its ranks and its description.
    pub info: String,
}

pub struct LevelUp {
    pub level: i32,
    pub skills: SkillSheet,
    /// Each skill's name.
    pub skill_names: Vec<String>,
    /// The perks page, once the skills page was passed at a level that brings a perk.
    pub perks: Option<PerkSheet>,
    pub perk_rows: Vec<PerkRow>,
    pub on_perks: bool,
    pub sel: usize,
    /// The level brings a perk.
    perk_level: bool,
    /// The skill points given are in the game.
    applied: bool,
    /// How long the stick or the pad has been held towards a change.
    held: f32,
    pub words: Words,
}

/// The menu's words in the game's language.
pub struct Words {
    pub title: String,
    pub next: String,
    pub done: String,
    pub back: String,
    pub reset: String,
    /// "Level" alone.
    pub level: String,
    skill_points: [String; 2],
    choose_perk: [String; 2],
}

impl Words {
    fn of(g: &Game, level: i32) -> Words {
        Words {
            title: counted(&word(g, "sLevelUpTitleText", "WELCOME TO LEVEL %d"), &[level]),
            next: word(g, "sContinue", "Continue"),
            done: word(g, "sDone", "Done"),
            back: word(g, "sBack", "Back"),
            reset: word(g, "sReset", "Reset"),
            level: word(g, "sLevelAbbrev", "Level"),
            skill_points: [word(g, "sLevelUpSkillCounter", "ASSIGN 1 SKILL POINT"), word(g, "sLevelUpSkillCounterPl", "ASSIGN %d SKILL POINTS")],
            choose_perk: [word(g, "sLevelUpPerkCounter", "CHOOSE 1 PERK"), word(g, "sLevelUpPerkCounterPl", "CHOOSE %d PERKS")],
        }
    }
}

/// "ASSIGN 5 SKILL POINTS": the form for one, or for more; nothing at none.
fn counter(forms: &[String; 2], n: i32) -> String {
    match n {
        n if n <= 0 => String::new(),
        1 => counted(&forms[0], &[1]),
        n => counted(&forms[1], &[n]),
    }
}

/// Which way a held direction changes a row again: the first after [`HOLD`], then every
/// [`AGAIN`] seconds [documented: levelup_menu.xml, left/right held repeats on a row].
const HOLD: f32 = 0.4;
const AGAIN: f32 = 1.0 / 12.0;

impl LevelUp {
    /// Takes the level earned and opens its menu; opened by a script (AdvancePCLevel),
    /// the level is already up.
    pub fn begin(g: &mut Game) -> LevelUp {
        let level = if g.menu == Some(menus::LEVEL_UP) { g.player_level() as i32 } else { fnv_game::experience::level_up(g) };
        let skills = SkillSheet::of_player(g, level);
        let skill_names = skills.skills.iter().map(|&s| fnv_game::chargen::skill_name(g, s)).collect();
        LevelUp {
            level,
            skills,
            skill_names,
            perks: None,
            perk_rows: Vec::new(),
            on_perks: false,
            sel: 0,
            perk_level: levelup::perk_due(g, level),
            applied: false,
            held: 0.0,
            words: Words::of(g, level),
        }
    }

    pub fn brings_perk(&self) -> bool {
        self.perk_level
    }

    pub fn rows(&self) -> usize {
        if self.on_perks { self.perk_rows.len() } else { self.skill_names.len() }
    }

    /// The line under the title: the points or perks still to give.
    pub fn counter(&self) -> String {
        match &self.perks {
            Some(p) if self.on_perks => counter(&self.words.choose_perk, p.left() as i32),
            _ => counter(&self.words.skill_points, self.skills.remaining()),
        }
    }

    /// Whether anything on this page is given out yet.
    pub fn given(&self) -> bool {
        match &self.perks {
            Some(p) if self.on_perks => !p.chosen.is_empty(),
            _ => (0..self.rows()).any(|i| self.skills.can_lower(i)),
        }
    }

    /// Everything given out on this page taken back (LUM_ResetButton).
    pub fn reset(&mut self) -> bool {
        if !self.given() {
            return false;
        }
        match self.perks.as_mut() {
            Some(p) if self.on_perks => p.chosen.clear(),
            _ => {
                for i in 0..self.skill_names.len() {
                    while self.skills.lower(i) {}
                }
            }
        }
        true
    }

    /// Whether Continue or Done may be pressed on this page.
    pub fn complete(&self) -> bool {
        match &self.perks {
            Some(p) if self.on_perks => p.complete(),
            _ => self.skills.complete(),
        }
    }

    /// The button that goes on: "Continue" before the perks page, else "Done".
    pub fn next_word(&self) -> &str {
        if self.perk_level && !self.on_perks { &self.words.next } else { &self.words.done }
    }

    /// Continue or Done pressed: the next page, or true when the level is done (then
    /// [`LevelUp::finish`]). Nothing while the page is not complete.
    pub fn next(&mut self, g: &mut Game) -> bool {
        if !self.complete() {
            return false;
        }
        if self.on_perks {
            return true;
        }
        if !self.applied {
            self.skills.apply(g);
            self.applied = true;
        }
        if !self.perk_level {
            return true;
        }
        let sheet = PerkSheet::of_player(g, self.level);
        self.perk_rows = sheet.perks.iter().map(|&id| perk_row(g, id, &self.words.level)).collect();
        self.perks = Some(sheet);
        if self.perk_rows.is_empty() {
            return true;
        }
        self.on_perks = true;
        self.sel = 0;
        false
    }

    /// Back to the skills page: the points are taken out of the game again.
    pub fn back(&mut self, g: &mut Game) {
        if !self.on_perks {
            return;
        }
        if self.applied {
            self.skills.undo(g);
            self.applied = false;
        }
        self.perks = None;
        self.perk_rows.clear();
        self.on_perks = false;
        self.sel = 0;
    }

    /// Takes the perk of the row picked, or gives it back.
    pub fn toggle_perk(&mut self) -> bool {
        let sel = self.sel;
        self.perks.as_mut().is_some_and(|p| p.perks.get(sel).copied().is_some_and(|id| p.toggle(id)))
    }

    /// `left` or `right` held: whether the row changes again now. A press is the caller's.
    pub fn held_again(&mut self, held: bool, dt: f32) -> bool {
        if !held {
            self.held = 0.0;
            return false;
        }
        self.held += dt;
        if self.held < HOLD {
            return false;
        }
        self.held -= AGAIN;
        true
    }

    /// The level is done: the perk gained and the menu closed, unless gaining it opened
    /// another menu in its place. A line for the log.
    pub fn finish(&self, g: &mut Game) -> String {
        let mut line = format!("Level {}: {} skill points spent", self.level, self.skills.points - self.skills.remaining());
        if let Some(p) = &self.perks {
            p.apply(g);
            for id in &p.chosen {
                line += &format!(", perk {}", g.data.name(*id));
            }
        }
        match g.menu {
            Some(code) if code != menus::LEVEL_UP => line += &format!("; menu {code} opened in its place"),
            _ => {
                g.close_menu();
            }
        }
        line
    }
}

fn perk_row(g: &Game, id: fnv_sim::FormId, level_word: &str) -> PerkRow {
    let (name, ranks, description) = g.perk_def(id).map_or_else(|| (g.data.name(id), 1, String::new()), |d| (d.name.clone(), d.ranks, d.description.clone()));
    let has = g.player.perks.get(&id).copied().unwrap_or(0);
    // The engine's line starts with "Level n" in English.
    let needs = fnv_game::chargen::requirement_line(g, id);
    let needs = match needs.strip_prefix("Level ") {
        Some(rest) => format!("{level_word} {rest}"),
        None => needs,
    };
    let needs = needs.trim_end().trim_end_matches(',');
    let info = format!("{}: {needs}\n{}: {ranks}\n\n{}", word(g, "sRequirementsText", "Req"), word(g, "sRanksText", "Ranks"), description.trim());
    PerkRow { label: levelup::perk_row(&name, has), name, info }
}
