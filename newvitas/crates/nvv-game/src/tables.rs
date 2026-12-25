// SPDX-License-Identifier: GPL-3.0-or-later
//! The table games' screens (blackjack, roulette, the slot machines, Caravan) with the
//! game's own pictures: the cards' faces and backs, the reels' symbols, the felts and the
//! Caravan table's boards, which `nvv-loading` cuts into `ui/tables/`.
//!
//! The information box at the lower left, the column of buttons at the lower right and the
//! line of news at the top right stand as the original's menus have them [documented:
//! black_jack_menu.xml, roulette_menu.xml, slot_machine_menu.xml, caravan_bet_menu.xml,
//! caravan_game_menu.xml]; the table itself is drawn from above [design: the original shows
//! it as 3D models].

use crate::menus::{button, Pad, V};
use nvv_render::ui::{Align, Ui, AMBER};
use nvv_render::Renderer;
use std::path::Path;

/// The card sheet: 16 cards across, 4 down; the suits in the order clubs, diamonds, hearts,
/// spades, ace to king, then two jokers and the backs.
pub const SHEET_COLS: usize = 16;
pub const SHEET_ROWS: usize = 4;
pub const JOKER: usize = 52;
/// The backs: the plain red one, Gomorrah's, the Tops', the Ultra-Luxe's.
pub const BACK: usize = 54;
pub const BACKS: usize = 4;
/// The reels' symbols in their sheet (4 across, 2 down), in the rules' order (Bell, BAR,
/// Seven, Lemon, Grapes, Orange, Cherry).
pub const SYMBOLS: usize = 7;

const WHITE: [f32; 4] = [1.0; 4];
/// The information box's and the buttons' size against the original's [design: the screen].
const SCALE: f32 = 1.1;

/// A card's place in the sheet; `suit` 0 clubs, 1 diamonds, 2 hearts, 3 spades; `rank` 1 to 13.
pub fn card_cell(suit: usize, rank: usize) -> usize {
    suit.min(3) * 13 + rank.clamp(1, 13) - 1
}

/// The back of a deck named by its texture (the casino record's).
pub fn back_of(texture: &str) -> usize {
    let t = texture.to_ascii_lowercase();
    ["deckg", "deckt", "decku"].iter().position(|d| t.contains(d)).map_or(0, |k| k + 1)
}

fn cell_uv(cell: usize, cols: usize, rows: usize) -> [f32; 4] {
    let (c, r) = ((cell % cols) as f32, (cell / cols) as f32);
    [c / cols as f32, r / rows as f32, (c + 1.0) / cols as f32, (r + 1.0) / rows as f32]
}

/// Which table is open: only its own pictures are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    Blackjack,
    Roulette,
    Slots,
    Caravan,
}

#[derive(Default)]
pub struct TableArt {
    pub cards: Option<usize>,
    pub symbols: Option<usize>,
    /// The table's surface.
    pub felt: Option<usize>,
    /// Blackjack's and roulette's printed felts, the slot machine's window.
    pub print: Option<usize>,
}

impl TableArt {
    pub fn load(r: &mut Renderer, cooked: &Path, kind: TableKind) -> TableArt {
        let dir = cooked.join("ui").join("tables");
        let mut load = |n: &str| {
            let bytes = nvv_cooked::files::read(dir.join(format!("{n}.dds"))).ok()?;
            let gl = &r.gl;
            r.textures.load_dds(gl, &format!("table_{n}"), &bytes, 0)
        };
        match kind {
            TableKind::Blackjack => TableArt { cards: load("cards"), felt: load("baize"), print: load("blackjack"), ..Default::default() },
            TableKind::Roulette => TableArt { felt: load("baize"), print: load("roulette"), ..Default::default() },
            TableKind::Slots => TableArt { symbols: load("symbols"), print: load("slot"), ..Default::default() },
            TableKind::Caravan => TableArt { cards: load("cards"), felt: load("boards"), ..Default::default() },
        }
    }

    pub fn free(&mut self, r: &mut Renderer) {
        let gl = &r.gl;
        for t in [self.cards.take(), self.symbols.take(), self.felt.take(), self.print.take()].into_iter().flatten() {
            r.textures.free(gl, t);
        }
    }

    /// The surface over the whole screen with its print (its box and part of the picture),
    /// darker toward the screen's edges.
    pub fn surface(&self, ui: &mut Ui, plain: [f32; 4], print: Option<([f32; 4], [f32; 4])>) {
        const LIGHT: [f32; 4] = [0.8, 0.8, 0.8, 1.0];
        match self.felt {
            Some(t) => ui.image(t, 0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 1.0, 544.0 / 960.0], LIGHT),
            None => ui.rect(0.0, 0.0, 960.0, 544.0, plain),
        }
        if let (Some(t), Some((at, uv))) = (self.print, print) {
            ui.image(t, at[0], at[1], at[2], at[3], uv, LIGHT);
        }
        edges(ui);
    }

    /// A card of the sheet (`cell`) in a box, with its shadow; `name` is written on a plain
    /// card where the sheet is missing.
    #[allow(clippy::too_many_arguments)]
    pub fn card(&self, ui: &mut Ui, cell: usize, name: &str, x: f32, y: f32, w: f32, h: f32, light: f32) {
        ui.rect(x + 2.0, y + 3.0, w, h, [0.0, 0.0, 0.0, 0.45]);
        match self.cards {
            Some(t) => ui.image(t, x, y, w, h, cell_uv(cell, SHEET_COLS, SHEET_ROWS), [light, light, light, 1.0]),
            None => {
                ui.rect(x, y, w, h, [0.93 * light, 0.9 * light, 0.82 * light, 1.0]);
                ui.text(3, x + w * 0.5, y + 4.0, 0.9, [0.1, 0.08, 0.06, 1.0], Align::Center, name);
            }
        }
    }

    /// A reel's symbol, twice as wide as high.
    pub fn symbol(&self, ui: &mut Ui, symbol: usize, name: &str, x: f32, y: f32, w: f32, h: f32, light: f32) {
        match self.symbols {
            Some(t) => ui.image(t, x, y, w, h, cell_uv(symbol.min(SYMBOLS - 1), 4, 2), [light, light, light, 1.0]),
            None => {
                ui.rect(x, y, w, h, [0.9 * light, 0.88 * light, 0.82 * light, 1.0]);
                ui.text(3, x + w * 0.5, y + h * 0.5 - 12.0, 1.0, [0.1, 0.08, 0.06, 1.0], Align::Center, name);
            }
        }
    }

    /// The part of a reel's symbol between two heights (0 its top, 1 its bottom).
    #[allow(clippy::too_many_arguments)]
    pub fn symbol_part(&self, ui: &mut Ui, symbol: usize, x: f32, y: f32, w: f32, h: f32, light: f32, [a, b]: [f32; 2]) {
        match self.symbols {
            Some(t) => {
                let [u0, v0, u1, v1] = cell_uv(symbol.min(SYMBOLS - 1), 4, 2);
                ui.image(t, x, y + h * a, w, h * (b - a), [u0, v0 + (v1 - v0) * a, u1, v0 + (v1 - v0) * b], [light, light, light, 1.0]);
            }
            None => ui.rect(x, y + h * a, w, h * (b - a), [0.9 * light, 0.88 * light, 0.82 * light, 1.0]),
        }
    }

    /// A picture's part over a box.
    pub fn part(ui: &mut Ui, t: usize, at: [f32; 4], uv: [f32; 4]) {
        ui.image(t, at[0], at[1], at[2], at[3], uv, WHITE);
    }
}

/// The screen's edges in shadow, a few soft steps [design].
fn edges(ui: &mut Ui) {
    for k in 0..6 {
        let (o, a) = (k as f32 * 9.0, 0.16 * (1.0 - k as f32 / 6.0));
        let c = [0.0, 0.0, 0.0, a];
        ui.rect(0.0, 0.0, 960.0, 54.0 - o, c);
        ui.rect(0.0, 490.0 + o, 960.0, 54.0 - o, c);
        ui.rect(0.0, 0.0, 70.0 - o, 544.0, c);
        ui.rect(890.0 + o, 0.0, 70.0 - o, 544.0, c);
    }
}

/// An amber frame around a box.
pub fn frame(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
    for (rx, ry, rw, rh) in [(x - 2.0, y - 2.0, w + 4.0, 2.0), (x - 2.0, y + h, w + 4.0, 2.0), (x - 2.0, y, 2.0, h), (x + w, y, 2.0, h)] {
        ui.rect(rx, ry, rw, rh, AMBER);
    }
}

/// The information box at the lower left: an upright fading at its top, a line below fading
/// to the right, a title and a figure a row, 45 units apart.
pub fn info_box(ui: &mut Ui, rows: &[(String, String)]) {
    let v = V::about(SCALE, 0.0, 960.0);
    let (x, bottom) = (30.0, 935.0);
    let h = 40.0 + 45.0 * rows.len() as f32;
    let top = bottom - h;
    let wide = rows.iter().map(|(a, b)| v.measure(ui, 7, a.trim()) + v.measure(ui, 7, b) + 60.0).fold(300.0f32, f32::max);
    v.backing(ui, x - 25.0, top - 20.0, wide + 110.0, h + 45.0, 0.72, 24.0);
    let steps = 6;
    for k in 0..steps {
        let a = (k as f32 + 0.5) / steps as f32;
        v.rect(ui, x, top + 5.0 * k as f32, 2.0, 5.0, [AMBER[0], AMBER[1], AMBER[2], a]);
        v.rect(ui, x + wide + 20.0 + 10.0 * k as f32, bottom, 10.0, 2.0, [AMBER[0], AMBER[1], AMBER[2], 1.0 - a]);
    }
    v.rect(ui, x, top + 30.0, 2.0, h - 30.0, AMBER);
    v.rect(ui, x, bottom, wide + 20.0, 2.0, AMBER);
    for (k, (title, figure)) in rows.iter().enumerate() {
        let y = top + 30.0 + 45.0 * k as f32;
        v.text(ui, 7, x + 20.0, y, AMBER, Align::Left, title.trim());
        v.text(ui, 7, x + 20.0 + wide, y, AMBER, Align::Right, figure);
    }
}

/// The column of buttons at the lower right, the last one at the bottom; a dim one does
/// nothing now.
pub fn buttons(ui: &mut Ui, rows: &[(&str, Pad, bool)]) {
    let v = V::about(SCALE, 960.0 / crate::mainmenu::UNIT, 960.0);
    let right = 960.0 / crate::mainmenu::UNIT - 35.0;
    let h = 41.0 * rows.len() as f32;
    let top = 930.0 - h;
    let labels: Vec<String> = rows.iter().map(|r| ui.own(r.0)).collect();
    let wide = labels.iter().map(|l| v.measure(ui, 2, l)).fold(0.0f32, f32::max) + 90.0;
    v.backing(ui, right - wide - 30.0, top - 25.0, wide + 60.0, h + 50.0, 0.72, 24.0);
    for (k, (r, label)) in rows.iter().zip(&labels).enumerate() {
        let on = if r.2 { 1.0 } else { 0.5 };
        button(ui, v, right, top + 41.0 * k as f32 + 5.0, label, r.1, [AMBER[0] * on, AMBER[1] * on, AMBER[2] * on, 1.0]);
    }
}

/// The line of news at the top right, smaller where it is long.
pub fn news(ui: &mut Ui, line: &str) {
    if line.is_empty() {
        return;
    }
    let k = crate::mainmenu::UNIT * SCALE;
    let k = k * (860.0 / ui.measure(7, k, line).max(1.0)).min(1.0);
    let w = ui.measure(7, k, line);
    ui.rect(960.0 - w - 44.0, 8.0, w + 34.0, 32.0, [0.0, 0.0, 0.0, 0.72]);
    ui.text(7, 932.0, 12.0, k, AMBER, Align::Right, line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_card_has_a_cell_of_its_own() {
        let mut seen = std::collections::HashSet::new();
        for s in 0..4 {
            for r in 1..=13 {
                assert!(seen.insert(card_cell(s, r)));
            }
        }
        assert_eq!(seen.len(), JOKER);
        assert!(BACK + BACKS <= SHEET_COLS * SHEET_ROWS);
        assert_eq!(cell_uv(17, SHEET_COLS, SHEET_ROWS), [1.0 / 16.0, 0.25, 2.0 / 16.0, 0.5]);
    }

    #[test]
    fn a_casinos_deck_has_its_back() {
        assert_eq!(back_of(r"Terminals\NV_PlayingCards\DeckT\CardT_Back.dds"), 2);
        assert_eq!(back_of(r"Terminals\NV_PlayingCards\DeckB\CardB_Back.dds"), 0);
        assert_eq!(back_of(""), 0);
    }
}
