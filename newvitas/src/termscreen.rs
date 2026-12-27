// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The terminals' screens: the menu, a note and the hacking game, as the original's
//! ComputersMenu and HackingMenu lay them out (`menus\computers_menu.xml`,
//! `menus\hacking_menu.xml`; ComputersMenu::DisplayTerminal @fnv 0x007586e0 and
//! DisplayNoteText @fnv 0x007590c0), in letters large enough for the Vita: the two header
//! lines and the server's in the middle, the welcome text, a line, the items (as many as
//! fit, scrolling), what the last did at the bottom; a note a page at a time.

use crate::gameterm::{HackSession, TermSession, TermView};
use nvv_game::dialogue::wrap;
use nvv_render::ui::{Align, Ui};

const GREEN: [f32; 4] = [0.45, 1.0, 0.55, 1.0];
const DIM: [f32; 4] = [0.45, 1.0, 0.55, 0.55];
const DARK: [f32; 4] = [0.0, 0.03, 0.01, 0.95];
/// The letters over a lit row (the menu file's 0, 5, 0).
const ON_LIT: [f32; 4] = [0.0, 0.02, 0.0, 1.0];
const FONT: u32 = 3;
const TEXT: f32 = 0.9;
const LINE: f32 = 24.0;
const ROW: f32 = 28.0;
const LEFT: f32 = 60.0;
const WIDTH: f32 = 840.0;
/// Under the header; above the pad's hints.
const TOP: f32 = 88.0;
const BOTTOM: f32 = 500.0;
/// The rows a menu always keeps room for, and the list's most (the menu file's 12).
const FEWEST: usize = 4;
const MOST: usize = 12;
const NOTE_LINES: usize = ((BOTTOM - TOP) / LINE) as usize;

/// Where the menu's parts stand.
pub struct Layout {
    welcome: Vec<String>,
    result: Vec<String>,
    /// The first row's top, and how many rows show.
    pub top: f32,
    pub rows: usize,
}

pub fn layout(ui: &Ui, s: &TermSession, v: &TermView) -> Layout {
    let result = if s.result.is_empty() { Vec::new() } else { wrap(ui, FONT, TEXT, WIDTH, &s.result) };
    let mut welcome = wrap(ui, FONT, TEXT, WIDTH, &v.text);
    while welcome.last().is_some_and(|l| l.trim().is_empty()) {
        welcome.pop();
    }
    // A long result and a long welcome give way to the items, the welcome first.
    let room = |w: usize, r: usize| (BOTTOM - TOP - 18.0 - (w + r) as f32 * LINE) / ROW;
    let need = v.items.len().clamp(1, FEWEST) as f32;
    let mut result = result;
    while room(welcome.len(), result.len()) < need && welcome.len() > 2 {
        welcome.pop();
    }
    while room(welcome.len(), result.len()) < need && result.len() > 1 {
        result.pop();
    }
    let top = TOP + welcome.len() as f32 * LINE + 14.0;
    let rows = (room(welcome.len(), result.len()).floor().max(1.0) as usize).min(MOST);
    Layout { welcome, result, top, rows }
}

/// The first row shown so that `sel` is among the `rows` of `n`, from where it was.
pub fn scrolled(first: usize, sel: usize, rows: usize, n: usize) -> usize {
    let first = first.min(sel).max((sel + 1).saturating_sub(rows));
    first.min(n.saturating_sub(rows))
}

/// The item under a tap.
pub fn item_at(l: &Layout, first: usize, n: usize, y: f32) -> Option<usize> {
    let k = ((y - l.top + 2.0) / ROW).floor();
    (k >= 0.0 && (k as usize) < l.rows).then(|| first + k as usize).filter(|&i| i < n)
}

/// How many pages a note's text takes.
pub fn note_pages(ui: &Ui, text: &str) -> usize {
    wrap(ui, FONT, TEXT, WIDTH, text).len().div_ceil(NOTE_LINES).max(1)
}

/// A small arrow: more rows that way.
fn arrow(ui: &mut Ui, x: f32, y: f32, down: bool, color: [f32; 4]) {
    for k in 0..5 {
        let half = if down { 5.0 - k as f32 } else { 1.0 + k as f32 };
        ui.rect(x - half, y + k as f32 * 1.6, half * 2.0, 1.6, color);
    }
}

fn header(ui: &mut Ui, server: u32) {
    ui.rect(0.0, 0.0, 960.0, 544.0, DARK);
    for (k, (key, english)) in [("sComputersHeader1", "ROBCO INDUSTRIES UNIFIED OPERATING SYSTEM"), ("sComputersHeader2", "COPYRIGHT 2075-2077 ROBCO INDUSTRIES")].into_iter().enumerate() {
        let w = ui.word(key, english);
        ui.text(FONT, 480.0, 10.0 + k as f32 * 22.0, 0.85, GREEN, Align::Center, &w);
    }
    let n = server.clamp(1, 10);
    let w = ui.word(&format!("sTerminalServerText{n}"), &format!("-Server {n}-"));
    ui.text(FONT, 480.0, 54.0, 0.85, GREEN, Align::Center, &w);
}

pub fn draw_terminal(ui: &mut Ui, s: &TermSession, v: &TermView) {
    header(ui, v.server);
    if let Some((_, text)) = &s.note {
        let lines = wrap(ui, FONT, TEXT, WIDTH, text);
        let pages = lines.len().div_ceil(NOTE_LINES).max(1);
        for (k, l) in lines.iter().skip(s.page * NOTE_LINES).take(NOTE_LINES).enumerate() {
            ui.text(FONT, LEFT, TOP + k as f32 * LINE, TEXT, GREEN, Align::Left, l);
        }
        if pages > 1 {
            ui.text(FONT, LEFT, 512.0, 0.85, DIM, Align::Left, &format!("{}/{pages}", s.page + 1));
        }
        ui.text(FONT, 900.0, 512.0, 0.85, DIM, Align::Right, &ui.phrase("O) {Back}"));
        return;
    }
    let l = layout(ui, s, v);
    for (k, t) in l.welcome.iter().enumerate() {
        ui.text(FONT, LEFT, TOP + k as f32 * LINE, TEXT, GREEN, Align::Left, t);
    }
    ui.rect(LEFT, l.top - 9.0, WIDTH, 1.5, GREEN);
    let first = scrolled(s.first, s.sel, l.rows, v.items.len());
    for (k, (_, label)) in v.items.iter().enumerate().skip(first).take(l.rows) {
        let y = l.top + (k - first) as f32 * ROW;
        let on = k == s.sel;
        if on {
            ui.rect(LEFT - 10.0, y - 2.0, WIDTH + 20.0, ROW - 2.0, [GREEN[0], GREEN[1], GREEN[2], 0.88]);
        }
        let label = ui.phrase(&format!("> {label}"));
        let scale = (WIDTH / ui.measure(FONT, 1.0, &label).max(1.0)).min(1.0);
        ui.text(FONT, LEFT, y, scale, if on { ON_LIT } else { GREEN }, Align::Left, &label);
    }
    // More above or below the rows shown.
    let last = l.top + l.rows as f32 * ROW;
    if first > 0 {
        arrow(ui, LEFT + WIDTH + 22.0, l.top + 8.0, false, GREEN);
    }
    if first + l.rows < v.items.len() {
        arrow(ui, LEFT + WIDTH + 22.0, last - 14.0, true, GREEN);
    }
    let y = BOTTOM - l.result.len() as f32 * LINE;
    for (k, t) in l.result.iter().enumerate() {
        let t = if k == 0 { format!("> {t}") } else { t.clone() };
        ui.text(FONT, LEFT, y + k as f32 * LINE, TEXT, GREEN, Align::Left, &t);
    }
    ui.text(FONT, 900.0, 512.0, 0.85, DIM, Align::Right, &ui.phrase("X) {Select}   O) {Back}"));
}

/// The hacking screen's layout: the left edge of each column (its address first), the
/// first row's top, a row's height, a character's width (font 3 at 0.9 is the game's
/// monospaced Monofonto).
fn hack_layout(ui: &Ui) -> ([f32; 2], f32, f32, f32) {
    let cw = ui.measure(3, 0.9, "W").max(8.0);
    let col_w = cw * (7.0 + fnv_game::hacking::ROW_CHARS as f32);
    ([40.0, 40.0 + col_w + 24.0], 132.0, 21.0, cw)
}

/// The dump character under a tap, if any.
pub fn hack_char_at(ui: Option<&Ui>, x: f32, y: f32) -> Option<usize> {
    use fnv_game::hacking::{Puzzle, ROWS, ROW_CHARS};
    let (cols, top, rh, cw) = hack_layout(ui?);
    let row = ((y - top) / rh).floor();
    if row < 0.0 || row >= ROWS as f32 {
        return None;
    }
    for (c, x0) in cols.iter().enumerate() {
        let start = x0 + cw * 7.0;
        let col = ((x - start) / cw).floor();
        if col >= 0.0 && col < ROW_CHARS as f32 {
            return Some(Puzzle::index(c, row as usize, col as usize));
        }
    }
    None
}

/// The hacking game, as the original's screen lays it out: the terminal's header, the
/// attempts left as solid blocks, two columns of 17 rows (address, 12 characters), the word
/// or symbol under the cursor lit, and the log at the right, newest at the bottom. Locked
/// out, only the two lines that say so.
pub fn draw_hacking(ui: &mut Ui, h: &HackSession) {
    use fnv_game::hacking::{State, COLUMNS, ROWS, ROW_CHARS};
    let p = &h.puzzle;
    ui.rect(0.0, 0.0, 960.0, 544.0, DARK);
    if p.state == State::LockedOut {
        for (k, (key, english)) in [("sHackingLockout3", "TERMINAL LOCKED"), ("sHackingLockout4", "PLEASE CONTACT AN ADMINISTRATOR")].into_iter().enumerate() {
            let w = ui.word(key, english);
            ui.text(FONT, 480.0, 236.0 + k as f32 * 32.0, 1.0, GREEN, Align::Center, &w);
        }
        ui.text(FONT, 920.0, 512.0, 0.8, DIM, Align::Right, &ui.phrase("O) {Exit}"));
        return;
    }
    let title = ui.word("sHackingHeader", "ROBCO INDUSTRIES (TM) TERMLINK PROTOCOL");
    ui.text(3, 40.0, 24.0, 0.9, GREEN, Align::Left, &title);
    // One attempt left: the warning in the place of the password's line.
    let state = if p.attempts <= 1 { ui.word("sHackingWarning", "!!! WARNING: LOCKOUT IMMINENT !!!") } else { ui.own("ENTER PASSWORD NOW") };
    ui.text(3, 40.0, 52.0, 0.9, GREEN, Align::Left, &state);
    let attempts = format!("{} {}", p.attempts, ui.own("ATTEMPT(S) LEFT:"));
    ui.text(3, 40.0, 92.0, 0.9, GREEN, Align::Left, &attempts);
    let (cols, top, rh, cw) = hack_layout(ui);
    let x = 40.0 + ui.measure(3, 0.9, &attempts) + cw;
    for k in 0..p.attempts {
        ui.rect(x + f32::from(k) * cw * 2.0, 93.0, cw * 1.1, 17.0, GREEN);
    }
    let lit = p.span(p.target(h.cursor));
    for (c, x0) in cols.iter().enumerate().take(COLUMNS) {
        for row in 0..ROWS {
            let y = top + row as f32 * rh;
            ui.text(3, *x0, y, 0.9, GREEN, Align::Left, &format!("0x{:04X}", p.row_address(c, row)));
            let start = x0 + cw * 7.0;
            for col in 0..ROW_CHARS {
                let i = fnv_game::hacking::Puzzle::index(c, row, col);
                let x = start + col as f32 * cw;
                let on = lit.contains(&i);
                if on {
                    ui.rect(x, y - 1.0, cw, rh - 2.0, GREEN);
                }
                let ch = p.chars[i].to_string();
                ui.text(3, x, y, 0.9, if on { ON_LIT } else { GREEN }, Align::Left, &ch);
            }
        }
    }
    // The log, newest at the bottom, with the pick under the cursor last.
    let x = cols[1] + cw * (7.0 + ROW_CHARS as f32) + 24.0;
    let bottom = top + (ROWS as f32 - 1.0) * rh;
    ui.text(3, x, bottom, 0.9, GREEN, Align::Left, &format!(">{}", p.text(p.target(h.cursor))));
    for (k, l) in p.log.iter().rev().take(15).enumerate() {
        ui.text(3, x, bottom - (k + 1) as f32 * rh, 0.9, GREEN, Align::Left, l);
    }
    ui.text(3, 920.0, 512.0, 0.8, DIM, Align::Right, &ui.phrase("X) {Select}   O) {Exit}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_menu_scrolls_only_as_far_as_the_picked_row() {
        assert_eq!(scrolled(0, 3, 5, 9), 0);
        assert_eq!(scrolled(0, 5, 5, 9), 1);
        assert_eq!(scrolled(4, 8, 5, 9), 4);
        assert_eq!(scrolled(4, 6, 5, 9), 4, "back up within the rows shown moves nothing");
        assert_eq!(scrolled(4, 2, 5, 9), 2);
        assert_eq!(scrolled(3, 0, 5, 2), 0, "a shorter menu starts at its top");
    }

    #[test]
    fn a_tap_finds_its_row() {
        let l = Layout { welcome: Vec::new(), result: Vec::new(), top: 100.0, rows: 4 };
        assert_eq!(item_at(&l, 2, 9, 130.0), Some(3));
        assert_eq!(item_at(&l, 2, 3, 130.0), None);
        assert_eq!(item_at(&l, 0, 9, 90.0), None);
        assert_eq!(item_at(&l, 0, 9, 240.0), None);
    }
}
