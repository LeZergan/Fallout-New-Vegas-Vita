//! The casinos' games from NVForever's rules (`fnv_game::blackjack`, `roulette`, `slots`,
//! `casino`; NVForever docs/spec-notes/blackjack.md, roulette.md, slots.md): a table's or a
//! machine's script asks for its menu (ShowBlackJackMenuParams, ShowRouletteMenuParams,
//! ShowSlotMachineMenuParams); the player plays with the casino's chips; each round's net
//! goes into the player's chips and the casino's earnings (the winnings levels its scripts
//! read, the ban at the max winnings).
//!
//! Drawn from above with the game's own cards, felts and reels (`nvv_game::tables`), the
//! figures and buttons where the original's menus have them.

use crate::gamelayer::GameLayer;
use fnv_game::{blackjack as bj, casino, roulette as rl, slots as sl};
use fnv_sim::FormId;
use nvv_game::menus::Pad;
use nvv_game::tables::{self, TableArt, TableKind};
use nvv_render::ui::{Align, Ui, AMBER};
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;

pub enum Kind {
    Blackjack(bj::Table),
    Roulette { table: rl::Table, point: String, last: Option<u8> },
    Slots { limits: sl::Limits, reel: Vec<u8>, stops: [usize; sl::REELS], win: Option<u32> },
}

pub struct CasinoSession {
    pub casino: u32,
    pub name: String,
    pub chip: u32,
    pub max_winnings: u32,
    pub bet: u32,
    pub kind: Kind,
    pub msg: String,
    /// Its deck's back (`tables::BACK` on).
    back: usize,
    rng: ChaCha8Rng,
}

/// What a press came to.
pub enum Step {
    Stay,
    /// The player leaves (or is shown out: banned).
    Leave(String),
}

impl CasinoSession {
    pub fn table(&self) -> TableKind {
        match self.kind {
            Kind::Blackjack(_) => TableKind::Blackjack,
            Kind::Roulette { .. } => TableKind::Roulette,
            Kind::Slots { .. } => TableKind::Slots,
        }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Blackjack(_) => "BLACKJACK",
            Kind::Roulette { .. } => "ROULETTE",
            Kind::Slots { .. } => "SLOTS",
        }
    }
}

impl GameLayer {
    /// A casino game a script asked for, opened (or why not, as a line).
    pub fn take_casino(&mut self) -> Option<Result<CasinoSession, String>> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (casino_id, min_bet, max_bet, max_w, kind) = if let Some(r) = (!g.blackjack_requests.is_empty()).then(|| g.blackjack_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.max_winnings, 0)
        } else if let Some(r) = (!g.roulette_requests.is_empty()).then(|| g.roulette_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.max_winnings, 1)
        } else if let Some(r) = (!g.slots_requests.is_empty()).then(|| g.slots_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.max_winnings, 2)
        } else {
            return None;
        };
        let def = g.data.casinos.get(&casino_id).cloned().unwrap_or_default();
        let chip = casino::chip(g, casino_id);
        let chips = chip.and_then(|c| g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.count(c))).unwrap_or(0).max(0) as u32;
        let max = casino::max_winnings(g, casino_id, max_w);
        let name = if def.name.trim().is_empty() { g.data.name(casino_id) } else { def.name.clone() };
        if let Err(c) = casino::opening(g, casino_id, chips, max) {
            return Some(Err(casino::closed_line(c, &name)));
        }
        let seed = (g.time * 1000.0) as u64 ^ casino_id.0 as u64;
        let rng = ChaCha8Rng::seed_from_u64(seed);
        let (min_bet, max_bet) = (min_bet.max(1), max_bet.max(min_bet.max(1)));
        let kind = match kind {
            0 => {
                let rules = bj::Rules { min_bet, max_bet, payout: if def.payout > 0.0 { def.payout } else { 1.5 }, stay_soft17: def.stay_soft17 };
                let table_rng = ChaCha8Rng::seed_from_u64(seed.rotate_left(17));
                Kind::Blackjack(bj::Table::new(rules, def.decks.max(1), if def.shuffle_share > 0.0 { def.shuffle_share } else { 0.7 }, table_rng))
            }
            1 => Kind::Roulette { table: rl::Table::new(min_bet, max_bet), point: "B10".into(), last: None },
            _ => Kind::Slots { limits: sl::Limits::new(min_bet, max_bet), reel: sl::reel(&def.reel_stops), stops: [0; sl::REELS], win: None },
        };
        Some(Ok(CasinoSession { casino: casino_id.0, name, chip: chip.map_or(0, |c| c.0), max_winnings: max, bet: min_bet, kind, msg: String::new(), back: tables::back_of(def.back_texture.as_deref().unwrap_or("")), rng }))
    }

    /// The casino's count of the player's winnings.
    pub fn casino_earned(&self, s: &CasinoSession) -> i64 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        g.player.casino_earnings.get(&FormId(s.casino)).copied().unwrap_or(0) as i64
    }

    /// The player's chips of the session's casino.
    pub fn casino_chips(&self, s: &CasinoSession) -> u32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).map_or(0, |i| i.count(FormId(s.chip)).max(0) as u32)
    }

    /// One more round of a table game: its statistic, and the challenges that count it.
    fn casino_played(&mut self, stat: u16) {
        if let GameLayer::Running(g, ..) = self {
            g.count_stat(stat, 1.0);
        }
    }

    /// A round's net into the player's chips and the casino's earnings; whether the casino
    /// now shows the player out (the max winnings reached).
    fn casino_settle(&mut self, s: &CasinoSession, net: i64) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let chip = FormId(s.chip);
        if net > 0 {
            let _ = g.world.add_item(FormId::PLAYER_REF, chip, net as i32);
        } else if net < 0 {
            let _ = g.world.remove_item(FormId::PLAYER_REF, chip, (-net) as i32);
        }
        casino::add_earnings(g, FormId(s.casino), net, s.max_winnings);
        let chips = g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).map_or(0, |i| i.count(chip).max(0) as u32);
        casino::opening(g, FormId(s.casino), chips.max(1), s.max_winnings).is_err()
    }

    /// One frame's presses at the table (`left`/`right` … the pad's, `l`/`r` the shoulders).
    #[allow(clippy::too_many_arguments)]
    pub fn casino_input(&mut self, s: &mut CasinoSession, up: bool, down: bool, left: bool, right: bool, cross: bool, square: bool, triangle: bool, l: bool, r: bool, circle: bool) -> Step {
        let chips = self.casino_chips(s);
        let mut net: Option<i64> = None;
        match &mut s.kind {
            Kind::Blackjack(t) => {
                use bj::{Action, Phase};
                let playing = t.phase == Phase::Playing;
                if circle && !playing {
                    return Step::Leave(String::new());
                }
                if !playing {
                    if left || right {
                        s.bet = t.step_bet(s.bet, right, chips);
                    }
                    if cross {
                        s.bet = t.clamp_bet(s.bet, chips);
                        match t.deal(s.bet, chips) {
                            Ok(ev) => {
                                self.casino_played(fnv_game::misc_stats::BLACKJACK_GAMES_PLAYED);
                                s.msg = String::new();
                                net = settled(&ev);
                            }
                            Err(e) => {
                                crate::info!("Blackjack: no deal ({e:?})");
                                s.msg = "That bet cannot be made.".into();
                            }
                        }
                    }
                } else {
                    let legal = t.legal(chips);
                    let action = if cross {
                        Some(Action::Hit)
                    } else if square {
                        Some(Action::Stay)
                    } else if triangle {
                        Some(Action::Double)
                    } else if l {
                        Some(Action::Split)
                    } else if r {
                        Some(Action::Surrender)
                    } else if up || down {
                        Some(Action::Switch)
                    } else {
                        None
                    };
                    if let Some(a) = action.filter(|a| legal.allows(*a)) {
                        match t.act(a, chips) {
                            Ok(ev) => net = settled(&ev),
                            Err(e) => {
                                crate::info!("Blackjack: {e:?}");
                                s.msg = "That cannot be done now.".into();
                            }
                        }
                    }
                }
                if let Some(n) = net {
                    s.msg = match n {
                        n if n > 0 => format!("{{You win}} {n}"),
                        0 => "Push".into(),
                        n => format!("{{You lose}} {}", -n),
                    };
                }
            }
            Kind::Roulette { table, point, last } => {
                if circle {
                    if table.total() == 0 {
                        return Step::Leave(String::new());
                    }
                    s.msg = "Take back your bets or spin first.".into();
                }
                let step = |p: &str, dx: f32, dy: f32| rl::neighbour(p, dx, dy);
                let moved = if left {
                    step(point, -1.0, 0.0)
                } else if right {
                    step(point, 1.0, 0.0)
                } else if up {
                    step(point, 0.0, 1.0)
                } else if down {
                    step(point, 0.0, -1.0)
                } else {
                    None
                };
                if let Some(p) = moved {
                    *point = p;
                    // The news line goes back to the place's own words.
                    s.msg.clear();
                }
                if l || r {
                    s.bet = table.step_bet(s.bet, r);
                }
                if cross {
                    match table.place(point, s.bet, chips) {
                        Ok(on) => s.msg = format!("{}   [{on}]", spot_words(point)),
                        Err(e) => {
                            crate::info!("Roulette: not placed ({e:?})");
                            s.msg = "That bet cannot be made.".into();
                        }
                    }
                }
                if square {
                    if let Ok(back) = table.remove(point) {
                        s.msg = format!("{}   [-{back}]", spot_words(point));
                    }
                }
                if triangle && table.total() > 0 {
                    let pocket = rl::spin(&mut s.rng);
                    let (_, n) = table.settle(pocket);
                    self.casino_played(fnv_game::misc_stats::ROULETTE_GAMES_PLAYED);
                    *last = Some(pocket);
                    let colour = rl::colour(pocket).name().to_lowercase();
                    s.msg = format!("{} {{{colour}}}: {}", rl::pocket_name(pocket), if n > 0 { format!("{{You win}} {n}") } else if n == 0 { "{You break even}".into() } else { format!("{{You lose}} {}", -n) });
                    net = Some(n);
                }
            }
            Kind::Slots { limits, reel, stops, win } => {
                if circle {
                    return Step::Leave(String::new());
                }
                if left || right {
                    s.bet = limits.step(s.bet, right, chips);
                }
                if cross {
                    let bet = limits.clamp(s.bet, chips);
                    if bet > chips || chips == 0 {
                        s.msg = "{Chips:} 0".into();
                    } else {
                        self.casino_played(fnv_game::misc_stats::SLOTS_GAMES_PLAYED);
                        *stops = sl::spin(&mut s.rng, reel.len().max(1));
                        let line = stops.map(|k| reel.get(k).copied().unwrap_or(0));
                        let m = sl::multiple(line);
                        *win = Some(m);
                        let n = bet as i64 * m as i64 - bet as i64;
                        s.msg = match sl::win_name(line) {
                            Some(_) if m > 0 => format!("{{You win}} {}", bet as i64 * m as i64),
                            _ => format!("{{You lose}} {bet}"),
                        };
                        net = Some(n);
                    }
                }
            }
        }
        if let Some(n) = net {
            if self.casino_settle(s, n) {
                return Step::Leave(format!("{} has asked you to leave: you have won too much", s.name));
            }
        }
        Step::Stay
    }
}

/// The net of a round that settled, if one did.
fn settled(ev: &[bj::Event]) -> Option<i64> {
    ev.iter().find_map(|e| match e {
        bj::Event::Settled { net, .. } => Some(*net),
        _ => None,
    })
}

/// A card's place in the sheet and its name.
fn cell(c: bj::Card) -> (usize, String) {
    let r = match c.rank() {
        1 => "A".to_string(),
        11 => "J".into(),
        12 => "Q".into(),
        13 => "K".into(),
        n => n.to_string(),
    };
    let suit = c.suit() as usize;
    (tables::card_cell(suit, c.rank() as usize), format!("{r}{}", ["C", "D", "H", "S"][suit.min(3)]))
}

/// A card on the casino's tables, in pixels.
const CARD: [f32; 2] = [76.0, 108.0];

/// A hand about (`cx`, `y`), its cards overlapping so that each one's corner shows.
#[allow(clippy::too_many_arguments)]
fn draw_hand(ui: &mut Ui, art: &TableArt, cards: &[Option<bj::Card>], back: usize, cx: f32, y: f32, room: f32, light: f32) {
    let (w, h) = (CARD[0], CARD[1]);
    let n = cards.len().max(1) as f32;
    let step = if n > 1.0 { ((room - w) / (n - 1.0)).min(w * 0.62) } else { 0.0 };
    let x0 = cx - (w + step * (n - 1.0)) * 0.5;
    for (k, c) in cards.iter().enumerate() {
        let (at, name) = c.map_or((tables::BACK + back, String::new()), cell);
        art.card(ui, at, &name, x0 + step * k as f32, y, w, h, light);
    }
}

/// The roulette felt's print in its picture (1024 x 512): the left edge of the numbers'
/// first column, a bet point's unit in texels across and down, the third row's middle
/// [observed: nv_roulette02.dds against the points' places, `rl::place`].
const FELT: (f32, f32, f32, f32) = (93.5, 17.83, 18.2, 51.0);
/// Where that picture lies on the screen.
const FELT_BOX: [f32; 4] = [120.0, 46.0, 720.0, 350.0];

/// Where a place of the points' model lies on the screen.
fn felt_at(x: f32, y: f32) -> (f32, f32) {
    let (u, v) = (FELT.0 + (x + 24.0) * FELT.1, FELT.3 + (10.67 - y) * FELT.2);
    (FELT_BOX[0] + u / 1024.0 * FELT_BOX[2], FELT_BOX[1] + v / 512.0 * FELT_BOX[3])
}

/// Draws the game over the view; `earned` is the casino's count of the player's winnings.
pub fn draw(ui: &mut Ui, art: &TableArt, s: &CasinoSession, chips: u32, earned: i64) {
    let mut info = vec![(ui.own("Current bet:"), s.bet.to_string())];
    let mut news = ui.phrase(&s.msg);
    let hints: Vec<(&str, Pad, bool)>;
    match &s.kind {
        Kind::Blackjack(t) => {
            use bj::{Action, Phase};
            // The print faces the dealer in its picture: turned to the player.
            art.surface(ui, [0.07, 0.25, 0.15, 1.0], Some(([0.0, 118.0, 960.0, 240.0], [1.0, 1.0, 0.0, 0.0])));
            let playing = t.phase == Phase::Playing;
            let shown: Vec<Option<bj::Card>> = t.dealer.iter().enumerate().map(|(k, c)| (k != 1 || t.hole_shown || !playing).then_some(*c)).collect();
            draw_hand(ui, art, &shown, s.back, 480.0, 18.0, 420.0, 1.0);
            if !t.dealer.is_empty() && (t.hole_shown || !playing) {
                total(ui, 480.0, 130.0, &bj::total(&t.dealer).0.to_string(), true);
            }
            let n = t.hands.len().max(1) as f32;
            let room = (560.0 / n).min(330.0);
            for (h, hand) in t.hands.iter().enumerate() {
                let cx = 480.0 + (h as f32 - (n - 1.0) * 0.5) * (room + 20.0);
                let active = !playing || h == t.active;
                let cards: Vec<Option<bj::Card>> = hand.cards.iter().map(|c| Some(*c)).collect();
                draw_hand(ui, art, &cards, s.back, cx, 300.0, room, if active { 1.0 } else { 0.6 });
                let (tot, soft) = hand.total();
                let state = hand.outcome.map_or(String::new(), |o| format!("  {}", ui.own(o.name())));
                let own = if t.hands.len() > 1 { format!(" ({})", hand.bet) } else { String::new() };
                total(ui, cx, 414.0, &format!("{tot}{}{own}{state}", if soft && tot < 21 { "*" } else { "" }), active);
            }
            hints = if playing {
                let l = t.legal(chips);
                let mut h = vec![("Hit", Pad::Cross, l.allows(Action::Hit)), ("Stay", Pad::Square, l.allows(Action::Stay)), ("Double", Pad::Triangle, l.allows(Action::Double)), ("Split", Pad::L, l.allows(Action::Split)), ("Surrender", Pad::R, l.allows(Action::Surrender))];
                h.retain(|r| r.2 || matches!(r.1, Pad::Cross | Pad::Square));
                h
            } else {
                vec![("Deal", Pad::Cross, true), ("Bet", Pad::Sides, true), ("Exit", Pad::Circle, true)]
            };
        }
        Kind::Roulette { table, point, last } => {
            art.surface(ui, [0.07, 0.25, 0.15, 1.0], Some((FELT_BOX, [0.0, 0.0, 1.0, 1.0])));
            for p in rl::points() {
                let Some((x, y)) = rl::place(&p).map(|(x, y)| felt_at(x, y)) else { continue };
                if art.print.is_none() {
                    if let Some(spot) = rl::spot(&p).filter(|s| s.numbers.len() == 1 || p.starts_with('S')) {
                        ui.text(3, x, y - 10.0, 0.7, [1.0; 4], Align::Center, &spot.label());
                    }
                }
                let on = table.on(&p);
                if on > 0 {
                    chip(ui, x, y, &on.to_string());
                }
            }
            if let Some((x, y)) = rl::place(point).map(|(x, y)| felt_at(x, y)) {
                tables::frame(ui, x - 15.0, y - 15.0, 30.0, 30.0);
            }
            if news.is_empty() {
                news = ui.phrase(&spot_words(point));
            }
            info.push((ui.own("Total bet:"), table.total().to_string()));
            if let Some(p) = last {
                let c = match rl::colour(*p) {
                    rl::Colour::Red => [0.6, 0.07, 0.05, 1.0],
                    rl::Colour::Black => [0.05, 0.05, 0.05, 1.0],
                    rl::Colour::Green => [0.05, 0.4, 0.12, 1.0],
                };
                ui.rect(20.0, 8.0, 52.0, 34.0, c);
                tables::frame(ui, 20.0, 8.0, 52.0, 34.0);
                ui.text(3, 46.0, 13.0, 1.1, [1.0; 4], Align::Center, &rl::pocket_name(*p));
            }
            let any = table.total() > 0;
            hints = vec![("Place bet", Pad::Cross, true), ("Remove bet", Pad::Square, table.on(point) > 0), ("Spin", Pad::Triangle, any), ("Decrease bet", Pad::L, true), ("Increase bet", Pad::R, true), ("Exit", Pad::Circle, !any)];
        }
        Kind::Slots { reel, stops, win, .. } => {
            ui.rect(0.0, 0.0, 960.0, 544.0, [0.035, 0.035, 0.04, 1.0]);
            // The machine's window, its plate behind the reels [observed:
            // nv_slotmachine-minigame01.dds].
            let at = [150.0, 48.0, 660.0, 372.0];
            match art.print {
                Some(t) => TableArt::part(ui, t, at, [0.117, 0.473, 0.467, 0.706]),
                None => ui.rect(at[0], at[1], at[2], at[3], [0.35, 0.05, 0.04, 1.0]),
            }
            let (w, h) = (164.0, 82.0);
            let n = reel.len().max(1);
            for (k, &stop) in stops.iter().enumerate() {
                let x = 480.0 + (k as f32 - 1.0) * (w + 8.0) - w * 0.5;
                for row in 0..3usize {
                    let sym = reel.get((stop + n + row - 1) % n).copied().unwrap_or(0) as usize;
                    let name = ui.own(sl::NAMES.get(sym).copied().unwrap_or("?"));
                    art.symbol(ui, sym, &name, x, 113.0 + row as f32 * h, w, h, if row == 1 { 1.0 } else { 0.42 });
                }
                // The drum's curve: dark at the top and the bottom.
                for e in 0..5 {
                    let a = 0.5 * (1.0 - e as f32 / 5.0);
                    ui.rect(x, 113.0 + e as f32 * 9.0, w, 9.0, [0.0, 0.0, 0.0, a]);
                    ui.rect(x, 113.0 + 3.0 * h - (e + 1) as f32 * 9.0, w, 9.0, [0.0, 0.0, 0.0, a]);
                }
            }
            if win.is_some_and(|m| m > 0) {
                tables::frame(ui, 480.0 - 1.5 * w - 12.0, 113.0 + h, 3.0 * w + 24.0, h);
            }
            hints = vec![("Spin", Pad::Cross, true), ("Bet", Pad::Sides, true), ("Exit", Pad::Circle, true)];
        }
    }
    info.push((ui.own("Chips:"), chips.to_string()));
    info.push((format!("{}:", s.name), format!("{earned:+}")));
    tables::info_box(ui, &info);
    tables::buttons(ui, &hints);
    tables::news(ui, &news);
}

/// A hand's total on a dark strip under it.
fn total(ui: &mut Ui, cx: f32, y: f32, line: &str, lit: bool) {
    let w = ui.measure(3, 1.0, line) + 18.0;
    ui.rect(cx - w * 0.5, y, w, 25.0, [0.0, 0.0, 0.0, 0.72]);
    let a = if lit { 1.0 } else { 0.55 };
    ui.text(3, cx, y + 2.0, 1.0, [AMBER[0], AMBER[1], AMBER[2], a], Align::Center, line);
}

/// A stack of chips on the felt with its worth.
fn chip(ui: &mut Ui, x: f32, y: f32, worth: &str) {
    ui.disk([x + 1.5, y + 2.0], 12.0, 0.0, None, [0.0, 0.0, 0.0, 0.5]);
    ui.disk([x, y], 12.0, 0.0, None, [0.9, 0.88, 0.8, 1.0]);
    ui.disk([x, y], 9.5, 0.0, None, [0.13, 0.2, 0.5, 1.0]);
    ui.text(3, x, y - 9.0, 0.62, [1.0; 4], Align::Center, worth);
}

/// A bet's words for `Ui::phrase`: its kind in braces, its numbers, what it pays.
fn spot_words(point: &str) -> String {
    rl::spot(point).map_or(String::new(), |sp| {
        let kind = sp.kind.name();
        format!("{}   {}:1", sp.label().replacen(kind, &format!("{{{kind}}}"), 1), sp.payout())
    })
}
