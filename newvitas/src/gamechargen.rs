//! Character creation on the Vita: the menus the opening's scripts open in NVForever's game
//! (`fnv_game::chargen`, its rules): the name (menu 1051), the Vigor Tester's
//! S.P.E.C.I.A.L. (1074), the tag skills (1048) and the traits (1084), drawn by the port in
//! the HUD's amber and answered with the pad or the front screen. The race and face menu
//! (1036) closes at once: the player keeps the default look (no face editor on the Vita).
//!
//! Each sheet starts from the player as the game holds them and changes nothing until Done
//! ([`GameLayer::chargen_done`]), which writes it into the game and closes the menu, so the
//! opening's scripts go on (Doc Mitchell's next line).

use crate::gamelayer::GameLayer;
use fnv_game::chargen::{self, SpecialSheet, TagSheet, TraitSheet};
use fnv_game::game::menus;
use fnv_sim::FormId;
use nvv_render::ui::{Align, Ui, AMBER};

/// The name's keys, laid out as on any keyboard, a row each; under them Shift, Space, Delete and Done ([`UNDER`]).
/// (Under GameOS there is no keyboard of the Vita's: these are the only ones.)
const KEYS: [&str; 4] = ["1234567890-", "QWERTYUIOP", "ASDFGHJKL'", "ZXCVBNM"];
/// The same for a copy in a Cyrillic code page: its own letters but Ё, which the game's font lacks (the Vita's
/// keyboard has the rest).
const CYRILLIC: [&str; 4] = ["1234567890-", "ЙЦУКЕНГШЩЗХЪ", "ФЫВАПРОЛДЖЭ'", "ЯЧСМИТЬБЮ"];

/// The keys of this copy's language.
fn keys() -> &'static [&'static str; 4] {
    if nvv_cooked::text::cyrillic() { &CYRILLIC } else { &KEYS }
}

/// The row under the keys: how wide each is, and what a touch on it does.
const UNDER: [(f32, usize); 4] = [(130.0, SHIFT), (250.0, SPACE), (170.0, DELETE), (170.0, DONE)];

/// The key `col` of `row`, large or small.
fn key(row: usize, col: usize, large: bool) -> Option<char> {
    let c = keys().get(row)?.chars().nth(col)?;
    if large { Some(c) } else { c.to_lowercase().next() }
}

pub enum Sheet {
    /// `fresh`: the name offered, which the first letter typed replaces. `shift`: large letters or small, where the
    /// player chose; else a word begins with a large one.
    Name { text: String, row: usize, col: usize, limit: usize, fresh: bool, shift: Option<bool> },
    Special { sheet: SpecialSheet, names: Vec<String> },
    /// The skills with their names and values now (a tagged one shows its bonus).
    Tags { sheet: TagSheet, rows: Vec<(u16, String)>, values: Vec<i32> },
    /// Each trait: its id, name, description, and whether its requirements are met.
    Traits { sheet: TraitSheet, rows: Vec<(FormId, String, String, bool)> },
}

pub struct Chargen {
    pub code: u16,
    pub sheet: Sheet,
    pub sel: usize,
    /// The screen's touch targets: (rectangle, what: a row, or a key `row * 100 + col`,
    /// or [`DONE`]).
    pub hits: Vec<([f32; 4], usize)>,
    /// A line under the name once the Vita's keyboard gave one.
    pub notice: Option<String>,
    words: Words,
}

/// The menus' words in the game's language (`%d`s in some).
struct Words {
    name: String,
    /// "Distribute %d points", "SKILLS: %d/%d", "%d TRAITS LEFT".
    points: String,
    skills: String,
    traits: String,
    traits_left: String,
    done: String,
    reset: String,
    delete: String,
}

impl Words {
    fn of(g: &fnv_game::Game) -> Words {
        use crate::gamewords::word;
        Words {
            name: word(g, "sEnterName", "NAME"),
            points: word(g, "sAttributesCount", "%d POINTS LEFT"),
            skills: word(g, "sSkillsTitle", "TAG SKILLS: %d/%d"),
            traits: word(g, "sTraitMenuTitleText", "CHOOSE UP TO %d TRAITS (OR NONE)"),
            traits_left: word(g, "sTraitMenuCounter", "%d TRAITS LEFT"),
            done: word(g, "sDone", "DONE"),
            reset: word(g, "sReset", "Reset"),
            delete: word(g, "sDelete", "DELETE"),
        }
    }
}

/// The Done button's touch target.
pub const DONE: usize = usize::MAX;
/// The name's Delete key's touch target.
pub const DELETE: usize = usize::MAX - 1;
/// The name's other wide keys.
pub const SHIFT: usize = usize::MAX - 3;
pub const SPACE: usize = usize::MAX - 4;
/// The Reset button's touch target (every sheet but the name's).
pub const RESET: usize = usize::MAX - 2;

impl Chargen {
    /// The record whose picture and words go beside the row picked: its kind (`AVIF` for
    /// an attribute or a skill, `PERK` for a trait) and its name as the Pip-Boy's STATS
    /// pages name it (`nvv_game::menus::ItemIcons::stat`).
    pub fn picked_stat(&self) -> Option<(&'static str, String)> {
        match &self.sheet {
            Sheet::Special { names, .. } => names.get(self.sel).map(|n| ("AVIF", n.clone())),
            Sheet::Tags { rows, .. } => rows.get(self.sel).map(|(_, n)| ("AVIF", n.clone())),
            Sheet::Traits { rows, .. } => rows.get(self.sel).map(|(_, n, ..)| ("PERK", n.clone())),
            Sheet::Name { .. } => None,
        }
    }

    /// Whether Done may be pressed now.
    pub fn complete(&self) -> bool {
        match &self.sheet {
            Sheet::Name { text, .. } => chargen::name_acceptable(text),
            // With every attribute at its top no point can be given: the menu may be left.
            Sheet::Special { sheet, .. } => sheet.complete() || sheet.remaining() > 0 && sheet.values.iter().all(|&v| v >= chargen::SPECIAL_MAX),
            Sheet::Tags { sheet, .. } => sheet.complete(),
            Sheet::Traits { .. } => true,
        }
    }

    fn rows(&self) -> usize {
        match &self.sheet {
            Sheet::Name { .. } => keys().len() + 1,
            Sheet::Special { names, .. } => names.len(),
            Sheet::Tags { rows, .. } => rows.len(),
            Sheet::Traits { rows, .. } => rows.len(),
        }
    }

    /// Whether the name's keys are large letters now.
    fn large(&self) -> bool {
        let Sheet::Name { text, fresh, shift, .. } = &self.sheet else { return false };
        shift.unwrap_or(*fresh || text.is_empty() || text.ends_with([' ', '-']))
    }

    /// A key of the name's keyboard typed: a letter's place (`row * 100 + col`), [`SHIFT`], [`SPACE`] or [`DELETE`].
    pub fn type_key(&mut self, what: usize) {
        let large = self.large();
        let Sheet::Name { text, limit, fresh, shift, .. } = &mut self.sheet else { return };
        let c = match what {
            SHIFT => {
                *shift = Some(!large);
                return;
            }
            DELETE => {
                // The name offered goes as one.
                if std::mem::take(fresh) { text.clear() } else { drop(text.pop()) }
                *shift = None;
                return;
            }
            SPACE => Some(' '),
            _ => key(what / 100, what % 100, large),
        };
        let Some(c) = c else { return };
        if std::mem::take(fresh) {
            text.clear();
        }
        if text.chars().count() < *limit && !(c == ' ' && text.is_empty()) {
            text.push(c);
            *shift = None;
        }
    }

    /// The name the Vita's own keyboard gave: the cursor on Done, so that CROSS takes it.
    pub fn typed(&mut self, name: String) {
        if let Sheet::Name { text, row, col, fresh, .. } = &mut self.sheet {
            (*text, *row, *col, *fresh) = (name, keys().len(), UNDER.len() - 1, false);
        }
    }

    /// Whether nothing was typed yet.
    pub fn untouched(&self) -> bool {
        matches!(self.sheet, Sheet::Name { fresh: true, .. })
    }

    /// The pad: UP/DOWN (and LEFT/RIGHT on the keyboard and the S.P.E.C.I.A.L.) move or
    /// change; CROSS takes (a key, a skill, a trait); SQUARE deletes a letter or
    /// takes everything back. Returns
    /// whether a tag or trait was toggled (`toggle` asked of the caller with the game).
    pub fn pad(&mut self, up: bool, down: bool, left: bool, right: bool, cross: bool, square: bool) -> Option<usize> {
        let n = self.rows().max(1);
        match &mut self.sheet {
            Sheet::Name { row, col, .. } => {
                let wide = |row: usize| keys().get(row).map_or(UNDER.len(), |k| k.chars().count());
                let was = wide(*row);
                if up {
                    *row = (*row + keys().len()) % (keys().len() + 1);
                }
                if down {
                    *row = (*row + 1) % (keys().len() + 1);
                }
                let width = wide(*row);
                if width != was {
                    // The key above or below, where that row has more or fewer.
                    *col = (*col * 2 + 1) * width / (2 * was);
                }
                if left {
                    *col = (*col + width - 1) % width;
                }
                if right {
                    *col = (*col + 1) % width;
                }
                *col = (*col).min(width - 1);
                let (r, c) = (*row, *col);
                if square {
                    self.type_key(DELETE);
                }
                if cross {
                    let what = if r >= keys().len() { UNDER[c].1 } else { r * 100 + c };
                    if what == DONE {
                        return Some(DONE);
                    }
                    self.type_key(what);
                }
                None
            }
            Sheet::Special { sheet, .. } => {
                if up {
                    self.sel = (self.sel + n - 1) % n;
                }
                if down {
                    self.sel = (self.sel + 1) % n;
                }
                if left {
                    sheet.lower(self.sel);
                }
                if right {
                    sheet.raise(self.sel);
                }
                square.then_some(RESET)
            }
            Sheet::Tags { .. } | Sheet::Traits { .. } => {
                if up {
                    self.sel = (self.sel + n - 1) % n;
                }
                if down {
                    self.sel = (self.sel + 1) % n;
                }
                if square { Some(RESET) } else { cross.then_some(self.sel) }
            }
        }
    }

    /// Reset: the attributes at the lowest they may have, the skills untagged but those that
    /// stay, no trait [fnv_decomp: CharGenMenu::ResetAttributesFunc 0x00754330, ResetSkillsFunc
    /// 0x007543c0, TraitMenu::DoClick 0x007e7280 case 5]. Whether anything changed.
    pub fn reset(&mut self) -> bool {
        let given = self.given();
        match &mut self.sheet {
            Sheet::Name { .. } => {}
            Sheet::Special { sheet, .. } => (0..7).for_each(|i| while sheet.lower(i) {}),
            Sheet::Tags { sheet, .. } => sheet.tagged = sheet.tagged.intersection(&sheet.locked).copied().collect(),
            Sheet::Traits { sheet, .. } => sheet.chosen.clear(),
        }
        given
    }

    /// Whether there is anything to take back.
    fn given(&self) -> bool {
        match &self.sheet {
            Sheet::Name { .. } => false,
            Sheet::Special { sheet, .. } => (0..7).any(|i| sheet.can_lower(i)),
            Sheet::Tags { sheet, .. } => sheet.tagged.iter().any(|t| !sheet.locked.contains(t)),
            Sheet::Traits { sheet, .. } => !sheet.chosen.is_empty(),
        }
    }
}

impl GameLayer {
    /// The Reflectron's Done: the player looks as picked (race, sex, hair, hair colour,
    /// eyes, head parts, the face's FaceGen values: `fnv_game::chargen::apply_look`).
    #[allow(clippy::type_complexity)]
    pub fn apply_player_look(&mut self, look: (u32, bool, Option<u32>, [u8; 3], Option<u32>, Vec<u32>, [Vec<f32>; 3])) {
        let GameLayer::Running(g, ..) = self else { return };
        let (race, female, hair, colour, eyes, parts, [fggs, fgga, fgts]) = look;
        chargen::apply_look(
            g,
            chargen::Look { race: FormId(race), female, hair: hair.map(FormId), hair_color: Some(colour), eyes: eyes.map(FormId), head_parts: parts.into_iter().map(FormId).collect(), fggs, fgga, fgts },
        );
    }

    /// The player's S.P.E.C.I.A.L. (Strength … Luck) and skills (name, value; every skill
    /// but Big Guns, in code order) as the game holds them now: what the Vigor Tester, the
    /// tag skills, the traits, perks and effects made of them (each its current value,
    /// within 1–10 and 0–100), for the Pip-Boy's STATS pages. None without the game.
    #[allow(clippy::type_complexity)]
    pub fn player_stats(&mut self) -> Option<(Vec<u32>, Vec<(String, u32)>)> {
        use fnv_game::actor_values::{BIG_GUNS, SKILLS, SPECIALS};
        let GameLayer::Running(g, ..) = self else { return None };
        let p = FormId::PLAYER_REF;
        let special = SPECIALS.map(|c| nvv_game::pipboy::stat_value(fnv_game::functions::actor_value_capped(g, p, c))).collect();
        let skills = SKILLS.filter(|&c| c != BIG_GUNS).map(|c| (chargen::skill_name(g, c), nvv_game::pipboy::stat_value(fnv_game::functions::actor_value_capped(g, p, c)))).collect();
        Some((special, skills))
    }

    /// The seven S.P.E.C.I.A.L. names as the game's records write them.
    pub fn special_names(&self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        (0..7).map(|i| chargen::skill_name(g, chargen::special_code(i))).collect()
    }

    /// Whether the player is a woman (the game's: GetPCIsSex).
    pub fn player_is_female(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.player.female.unwrap_or(false)
    }

    /// The player's look as the game has it (set in the Reflectron, kept in saves): race,
    /// sex, hair, hair colour, eyes, head parts, the face's symmetric shape values.
    #[allow(clippy::type_complexity)]
    pub fn player_look(&self) -> Option<(u32, bool, Option<u32>, Option<[u8; 3]>, Option<u32>, Vec<u32>, Vec<f32>)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let l = g.player.look.as_ref()?;
        Some((l.race.0, l.female, l.hair.map(|h| h.0), l.hair_color, l.eyes.map(|e| e.0), l.head_parts.iter().map(|h| h.0).collect(), l.fggs.clone()))
    }

    /// The player's FaceGen values as the game keeps them (symmetric, asymmetric, texture).
    pub fn player_look_fg(&self) -> Option<[Vec<f32>; 3]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let l = g.player.look.as_ref()?;
        Some([l.fggs.clone(), l.fgga.clone(), l.fgts.clone()])
    }

    /// The player is called `name` (the name menu's Done; also when the menu went away
    /// while the Vita's keyboard was up).
    pub fn set_player_name(&mut self, name: &str) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        chargen::apply_name(g, name);
        g.player.name.clone()
    }

    /// Closes NVForever's open menu (the face menu, which the port does not draw).
    pub fn close_menu_now(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.close_menu();
        }
    }

    /// The code of the menu NVForever has open, if any.
    pub fn menu_code(&self) -> Option<u16> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.menu
    }

    /// The character-creation menu NVForever has open, as a sheet to draw; the race menu
    /// is closed at once. None for any other menu.
    pub fn chargen_open(&mut self) -> Option<Chargen> {
        let GameLayer::Running(g, ..) = self else { return None };
        let code = g.menu?;
        let sheet = match code {
            menus::NAME => Sheet::Name { text: chargen::name_offered(g), row: 1, col: 0, limit: chargen::name_limit(g), fresh: true, shift: None },
            // The attributes page is the tag-skill menu's other face (AddSPECIALPoints, which
            // Intense Training's stages call; SetSPECIALPoints): told by what the script
            // asked for [NVForever `functions::ui::add_special_points`, spec-notes/levelup.md §8].
            code if code == menus::LOVE_TESTER || code == menus::TAG_SKILLS && g.ui.special.is_some() => {
                let sheet = SpecialSheet::for_menu(g);
                let names = (0..7).map(|i| chargen::skill_name(g, chargen::special_code(i))).collect();
                Sheet::Special { sheet, names }
            }
            menus::TAG_SKILLS => {
                let sheet = TagSheet::for_menu(g);
                let rows: Vec<(u16, String)> = sheet.skills.iter().map(|&c| (c, chargen::skill_name(g, c))).collect();
                let values = rows.iter().map(|(c, _)| sheet.value(g, *c)).collect();
                Sheet::Tags { sheet, rows, values }
            }
            menus::TRAITS => {
                let sheet = TraitSheet::of_player(g);
                let rows = sheet
                    .traits
                    .clone()
                    .into_iter()
                    .map(|t| {
                        let (name, desc) = g.perk_def(t).map_or((g.data.name(t), String::new()), |p| (p.name.clone(), p.description.clone()));
                        let ok = chargen::requirements_met(g, t);
                        (t, name, desc, ok)
                    })
                    .collect();
                Sheet::Traits { sheet, rows }
            }
            // The face menu has no screen here; the world closes it after a moment
            // (`close_menu_now`): the opening's MenuMode 1036 block moves VCG01 on while
            // it is open.
            menus::RACE => return None,
            _ => return None,
        };
        Some(Chargen { code, sheet, sel: 0, hits: Vec::new(), notice: None, words: Words::of(g) })
    }

    /// A skill tagged or untagged, or a trait taken or given back (row `i`); the values
    /// shown follow.
    pub fn chargen_toggle(&mut self, c: &mut Chargen, i: usize) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let reset = i == RESET && c.reset();
        match &mut c.sheet {
            Sheet::Tags { sheet, rows, values } => {
                let ok = reset || rows.get(i).is_some_and(|&(code, _)| sheet.toggle(code));
                *values = rows.iter().map(|(c, _)| sheet.value(g, *c)).collect();
                ok
            }
            Sheet::Traits { sheet, rows } => {
                reset || rows.get(i).is_some_and(|&(t, _, _, allowed)| sheet.toggle(t, allowed))
            }
            _ => reset,
        }
    }

    /// Done: the sheet written into the game and the menu closed. A line for the log.
    pub fn chargen_done(&mut self, c: &Chargen) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        let line = match &c.sheet {
            Sheet::Name { text, .. } => {
                chargen::apply_name(g, text);
                format!("name {}", g.player.name.clone().unwrap_or_default())
            }
            Sheet::Special { sheet, names } => {
                sheet.apply(g);
                format!("S.P.E.C.I.A.L. {}", names.iter().zip(sheet.values).map(|(n, v)| format!("{} {v}", n.chars().take(3).collect::<String>())).collect::<Vec<_>>().join(" "))
            }
            Sheet::Tags { sheet, rows, .. } => {
                sheet.apply(g);
                format!("tag skills {}", rows.iter().filter(|(c, _)| sheet.tagged.contains(c)).map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", "))
            }
            Sheet::Traits { sheet, rows } => {
                sheet.apply(g);
                format!("traits {}", rows.iter().filter(|(t, ..)| sheet.chosen.contains(t)).map(|(_, n, ..)| n.as_str()).collect::<Vec<_>>().join(", "))
            }
        };
        g.close_menu();
        format!("Character creation: {line}")
    }
}

/// Wraps `text` to lines of at most `chars` characters at spaces (and between Chinese
/// characters, each two wide).
fn wrap(text: &str, chars: usize) -> Vec<String> {
    let wide = |s: &str| s.chars().map(|c| if nvv_cooked::text::breaks_alone(c) { 2.0 } else { 1.0 }).sum::<f32>();
    nvv_cooked::text::wrap(text, chars as f32, wide)
}

/// The picked row's picture (a texture) and words, as the original's machine shows them
/// beside its list (the Vault Boy of the attribute, skill or trait and its description).
fn draw_stat(ui: &mut Ui, stat: &Option<(Option<usize>, String)>, x: f32, y: f32, w: f32) {
    let Some((pic, desc)) = stat else { return };
    let mut top = y;
    if let Some(t) = pic {
        let size = 150.0;
        ui.image(*t, x + (w - size) * 0.5, top, size, size, [0.0, 0.0, 1.0, 1.0], AMBER);
        top += size + 10.0;
    }
    // Smaller letters for the longest, so that the whole of it can be read.
    let (mut scale, mut lines) = (0.8, Vec::new());
    for s in [0.8, 0.7, 0.62, 0.55] {
        scale = s;
        let chars = ((w / (13.75 * s)) as usize).max(16);
        lines = desc.split('\n').flat_map(|p| wrap(p, chars)).collect::<Vec<String>>();
        if top + lines.len() as f32 * 27.5 * s <= 460.0 {
            break;
        }
    }
    for (k, l) in lines.iter().take(((508.0 - top) / (27.5 * scale)).max(0.0) as usize).enumerate() {
        ui.text(3, x, top + k as f32 * 27.5 * scale, scale, AMBER, Align::Left, l);
    }
}

/// A row's square, filled when it is chosen (the original's list marks).
fn mark(ui: &mut Ui, x: f32, y: f32, on: bool, col: [f32; 4]) {
    let s = 14.0;
    ui.rect(x, y, s, 2.0, col);
    ui.rect(x, y + s - 2.0, s, 2.0, col);
    ui.rect(x, y, 2.0, s, col);
    ui.rect(x + s - 2.0, y, 2.0, s, col);
    if on {
        ui.rect(x + 4.0, y + 4.0, s - 8.0, s - 8.0, col);
    }
}

/// Draws the sheet over the screen (the world dimmed) and notes its touch targets;
/// `stat`: the picked row's picture and words.
pub fn draw(ui: &mut Ui, c: &mut Chargen, stat: &Option<(Option<usize>, String)>) {
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.45];
    let lit = [AMBER[0], AMBER[1], AMBER[2], 0.22];
    c.hits.clear();
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.7]);
    ui.rect(80.0, 24.0, 800.0, 496.0, [0.02, 0.03, 0.02, 0.92]);
    ui.rect(80.0, 24.0, 800.0, 2.0, AMBER);
    ui.rect(80.0, 518.0, 800.0, 2.0, AMBER);
    let (complete, large) = (c.complete(), c.large());
    let sel = c.sel;
    let words = &c.words;
    use crate::gamewords::counted;
    match &c.sheet {
        Sheet::Name { text, row, col, .. } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, &words.name);
            ui.rect(260.0, 92.0, 440.0, 44.0, [0.0, 0.0, 0.0, 0.6]);
            ui.rect(260.0, 134.0, 440.0, 2.0, AMBER);
            ui.text(1, 480.0, 98.0, 1.1, AMBER, Align::Center, &format!("{text}_"));
            // (The Vita's own keyboard is not there under GameOS.)
            let more = if crate::gameos::on() { "L) {Shift}   []) {Delete}   START) {Done}" } else { "[]) {Delete}   START) {Done}   R) {The Vita's keyboard}" };
            let (hint, done) = (ui.phrase(more), ui.phrase("X) {Done}"));
            ui.text(3, 480.0, 142.0, 0.8, AMBER, Align::Center, &c.notice.clone().map_or(hint, |n| format!("{n}   {done}")));
            // Centred, each row by itself; large enough for a finger.
            let wide = keys().iter().map(|k| k.chars().count()).max().unwrap_or(1) as f32;
            let (step, high) = ((776.0 / wide).min(70.0), 60.0);
            for (r, line) in keys().iter().enumerate() {
                let n = line.chars().count();
                for k in 0..n {
                    let rect = [480.0 + (k as f32 - n as f32 * 0.5) * step + 3.0, 172.0 + r as f32 * high, step - 6.0, high - 6.0];
                    let on = *row == r && *col == k;
                    ui.rect(rect[0], rect[1], rect[2], rect[3], if on { lit } else { [0.0, 0.0, 0.0, 0.4] });
                    ui.text(3, rect[0] + rect[2] * 0.5, rect[1] + 14.0, 1.1, AMBER, Align::Center, &key(r, k, large).unwrap_or(' ').to_string());
                    c.hits.push((rect, r * 100 + k));
                }
            }
            let mut x = 480.0 - UNDER.iter().map(|u| u.0 + 6.0).sum::<f32>() * 0.5 + 3.0;
            let (shift, space) = (ui.phrase("{Shift}"), ui.phrase("{Space}"));
            for (k, (w, what)) in UNDER.into_iter().enumerate() {
                let rect = [x, 172.0 + keys().len() as f32 * high, w, high - 6.0];
                x += w + 6.0;
                let label = [&shift, &space, &words.delete, &words.done][k];
                let on = *row == keys().len() && *col == k || what == SHIFT && large;
                ui.rect(rect[0], rect[1], rect[2], rect[3], if on { lit } else { [0.0, 0.0, 0.0, 0.4] });
                ui.text(3, rect[0] + w * 0.5, rect[1] + 14.0, 1.0, if what == DONE && !complete { dim } else { AMBER }, Align::Center, label);
                c.hits.push((rect, what));
            }
        }
        Sheet::Special { sheet, names } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, "S.P.E.C.I.A.L.");
            ui.text(3, 480.0, 80.0, 0.9, AMBER, Align::Center, &format!("{}   UP/DOWN) LEFT/RIGHT)", counted(&words.points, &[sheet.remaining()])));
            for (i, n) in names.iter().enumerate() {
                let y = 120.0 + i as f32 * 44.0;
                let rect = [96.0, y - 4.0, 420.0, 40.0];
                if i == sel {
                    ui.rect(rect[0], rect[1], rect[2], rect[3], lit);
                }
                ui.text(3, 110.0, y + 4.0, 1.0, AMBER, Align::Left, n);
                ui.text(3, 380.0, y + 4.0, 1.0, if sheet.can_lower(i) { AMBER } else { dim }, Align::Center, "<");
                ui.text(1, 432.0, y, 1.1, AMBER, Align::Center, &format!("{:02}", sheet.values[i]));
                ui.text(3, 484.0, y + 4.0, 1.0, if sheet.remaining() > 0 && sheet.values[i] < chargen::SPECIAL_MAX { AMBER } else { dim }, Align::Center, ">");
                // Touch: the arrows lower and raise, the rest selects.
                c.hits.push(([350.0, y - 4.0, 60.0, 40.0], 1000 + i));
                c.hits.push(([456.0, y - 4.0, 60.0, 40.0], 2000 + i));
                c.hits.push((rect, i));
            }
            draw_stat(ui, stat, 540.0, 104.0, 320.0);
        }
        Sheet::Tags { sheet, rows, values } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, &counted(&words.skills, &[sheet.tagged.len() as i32, sheet.count as i32]));
            ui.text(3, 480.0, 76.0, 0.9, AMBER, Align::Center, "UP/DOWN) X)");
            for (i, (code, n)) in rows.iter().enumerate() {
                let y = 104.0 + i as f32 * 28.0;
                let rect = [96.0, y - 2.0, 420.0, 27.0];
                if i == sel {
                    ui.rect(rect[0], rect[1], rect[2], rect[3], lit);
                }
                let tagged = sheet.tagged.contains(code);
                mark(ui, 110.0, y + 5.0, tagged, AMBER);
                ui.text(3, 134.0, y, 0.95, AMBER, Align::Left, n);
                ui.text(3, 500.0, y, 0.95, AMBER, Align::Right, &values.get(i).copied().unwrap_or(0).to_string());
                c.hits.push((rect, i));
            }
            draw_stat(ui, stat, 540.0, 104.0, 320.0);
        }
        Sheet::Traits { sheet, rows } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, &counted(&words.traits, &[sheet.max as i32]));
            ui.text(3, 480.0, 76.0, 0.9, AMBER, Align::Center, &format!("{}   X)", counted(&words.traits_left, &[sheet.left() as i32])));
            let fit = 11usize;
            let start = sel.saturating_sub(fit - 1);
            for (k, i) in (start..rows.len()).take(fit).enumerate() {
                let (t, n, _, ok) = &rows[i];
                let y = 104.0 + k as f32 * 26.0;
                let rect = [100.0, y - 2.0, 330.0, 25.0];
                if i == sel {
                    ui.rect(rect[0], rect[1], rect[2], rect[3], lit);
                }
                let chosen = sheet.chosen.contains(t);
                let col = if *ok { AMBER } else { dim };
                mark(ui, 110.0, y + 5.0, chosen, col);
                ui.text(3, 134.0, y, 0.9, col, Align::Left, n);
                c.hits.push((rect, i));
            }
            match stat {
                Some(_) => draw_stat(ui, stat, 460.0, 104.0, 400.0),
                None => {
                    if let Some((_, _, d, _)) = rows.get(sel) {
                        for (k, l) in wrap(d, 34).iter().take(14).enumerate() {
                            ui.text(3, 460.0, 104.0 + k as f32 * 24.0, 0.85, AMBER, Align::Left, l);
                        }
                    }
                }
            }
        }
    }
    if !matches!(c.sheet, Sheet::Name { .. }) {
        let rect = [380.0, 466.0, 200.0, 44.0];
        ui.rect(rect[0], rect[1], rect[2], rect[3], if complete { lit } else { [0.0, 0.0, 0.0, 0.4] });
        ui.text(3, 480.0, 476.0, 1.0, if complete { AMBER } else { dim }, Align::Center, &format!("/\\) {}", words.done));
        c.hits.push((rect, DONE));
        let rect = [96.0, 466.0, 200.0, 44.0];
        let some = c.given();
        ui.rect(rect[0], rect[1], rect[2], rect[3], if some { lit } else { [0.0, 0.0, 0.0, 0.4] });
        ui.text(3, 196.0, 476.0, 1.0, if some { AMBER } else { dim }, Align::Center, &format!("[]) {}", words.reset));
        c.hits.push((rect, RESET));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> Chargen {
        let w = String::new;
        let words = Words { name: w(), points: w(), skills: w(), traits: w(), traits_left: w(), done: w(), reset: w(), delete: w() };
        let sheet = Sheet::Name { text: "Courier".into(), row: 1, col: 0, limit: 8, fresh: true, shift: None };
        Chargen { code: menus::NAME, sheet, sel: 0, hits: Vec::new(), notice: None, words }
    }

    fn text(c: &Chargen) -> &str {
        let Sheet::Name { text, .. } = &c.sheet else { panic!() };
        text
    }

    /// The key that writes `c`.
    fn on(c: char) -> usize {
        keys().iter().enumerate().find_map(|(r, l)| l.chars().position(|k| k == c).map(|k| r * 100 + k)).unwrap()
    }

    #[test]
    fn a_name_is_typed_as_on_a_telephone() {
        let mut c = sheet();
        assert!(c.untouched());
        // The first letter replaces the name offered; words begin large.
        for k in [on('J'), on('O'), SPACE, on('D'), on('O'), on('E')] {
            c.type_key(k);
        }
        assert_eq!(text(&c), "Jo Doe");
        c.type_key(SHIFT);
        for k in "XYZ".chars() {
            c.type_key(on(k));
        }
        assert_eq!(text(&c), "Jo DoeXy", "Shift for one letter, and no more than there is room for");
        c.type_key(DELETE);
        assert_eq!(text(&c), "Jo DoeX");
        // Delete takes the name offered as one, and no name begins with a space.
        let mut c = sheet();
        c.type_key(DELETE);
        c.type_key(SPACE);
        assert_eq!(text(&c), "");
        assert!(!c.complete());
    }

    #[test]
    fn the_pad_reaches_every_key() {
        let mut c = sheet();
        assert_eq!(c.pad(false, false, false, false, true, false), None);
        assert_eq!(text(&c), "Q");
        for _ in 0..3 {
            c.pad(false, true, false, false, false, false);
        }
        let at = |c: &Chargen| { let Sheet::Name { row, col, .. } = c.sheet else { panic!() }; (row, col) };
        assert_eq!(at(&c).0, keys().len());
        c.pad(false, false, true, false, false, false);
        assert_eq!(c.pad(false, false, false, false, true, false), Some(DONE));
        // Up from Done lands on the right side of the letters.
        c.pad(true, false, false, false, false, false);
        assert_eq!(at(&c), (3, 6));
        c.typed("Six".into());
        assert_eq!(c.pad(false, false, false, false, true, false), Some(DONE));
        assert_eq!(text(&c), "Six");
    }
}
