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
use nvv_game::hud::Face;
use nvv_game::menus::Pad;
use nvv_game::tables::{self, TableArt, TableKind};
use nvv_game::uisounds as snd;
use nvv_render::ui::{Align, Ui, AMBER};
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;
use std::time::Instant;

/// Seconds the games stay shut after one closed when a save was loaded since
/// (iAntiCheatDuration) [fnv_decomp: PlayerCharacter::CasinoAntiCheatCheck 0x00969b80].
const ANTI_CHEAT: f32 = 60.0;
/// Seconds the wheel turns, and the first reel; each reel after it as much longer.
const WHEEL_TIME: f32 = 3.0;
const REEL_TIME: f32 = 0.9;
const REEL_LAG: f32 = 0.45;
/// Seconds between two cards' sounds.
const CARD_GAP: f32 = 0.22;

/// When a game last closed, and whether a save was loaded since.
static CLOSED: std::sync::Mutex<(Option<Instant>, bool)> = std::sync::Mutex::new((None, false));

/// A save was loaded.
pub fn save_loaded() {
    CLOSED.lock().unwrap_or_else(|p| p.into_inner()).1 = true;
}

/// The seconds the games stay shut still, if they are.
fn shut_for() -> Option<u32> {
    let mut c = CLOSED.lock().unwrap_or_else(|p| p.into_inner());
    let left = c.0.map_or(0.0, |at| ANTI_CHEAT - at.elapsed().as_secs_f32());
    if c.1 && left >= 1.0 {
        return Some(left as u32);
    }
    *c = (None, false);
    None
}

pub enum Kind {
    Blackjack(bj::Table),
    Roulette { table: rl::Table, point: String, last: Option<u8> },
    /// `list`: the payout list is up.
    Slots { limits: sl::Limits, reel: Vec<u8>, stops: [usize; sl::REELS], win: Option<u32>, list: bool },
}

pub struct CasinoSession {
    pub casino: u32,
    pub name: String,
    pub chip: u32,
    /// Its chip's name, and how many the player came with.
    chip_name: String,
    brought: u32,
    pub max_winnings: u32,
    min_bet: u32,
    luck: i32,
    /// Seconds the reels or the wheel still turn, and what the round then comes to.
    pub turning: f32,
    coming: Option<Round>,
    /// The last round's winnings (the roulette's "Payout").
    paid: Option<u32>,
    /// The bet's raises in a row (the slots' three sounds).
    raises: usize,
    /// The sounds to come and the seconds until each.
    sounds: Vec<(f32, u32)>,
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
    /// The player leaves, or is shown out: what the corner of the screen says then.
    Leave(Vec<(String, Face)>),
}

/// A round's end, kept while the reels or the wheel turn.
struct Round {
    net: i64,
    msg: String,
    sound: u32,
}

/// "You win 25 chip(s)", with luck's words when it helped or hurt [fnv_decomp:
/// SlotMachineMenu::DoIdle 0x007c2c70, RouletteMenu::DoIdle 0x007bd2a0].
fn result_words(net: i64, lucky: bool, unlucky: bool) -> String {
    let words = match net {
        0 => return "You break even".into(),
        n if n > 0 && lucky => "{You feel lucky. You win}",
        n if n > 0 => "{You win}",
        _ if unlucky => "{You feel unlucky. You lose}",
        _ => "{You lose}",
    };
    format!("{words} {} {{chip}}{{(s)}}", net.abs())
}

impl CasinoSession {
    fn sound(&mut self, id: u32) {
        self.sounds.push((0.0, id));
    }

    /// The sounds due after `dt` more seconds.
    pub fn sounds_due(&mut self, dt: f32) -> Vec<u32> {
        let mut due = Vec::new();
        self.sounds.retain_mut(|(left, id)| {
            *left -= dt;
            if *left <= 0.0 {
                due.push(*id);
            }
            *left > 0.0
        });
        due
    }

    /// The cards' sounds, one after another, then the round's end.
    fn card_sounds(&mut self, ev: &[bj::Event]) {
        let mut at = 0.0;
        for e in ev {
            let id = match e {
                bj::Event::Shuffled => snd::BLACKJACK_SHUFFLE,
                bj::Event::Card { .. } => snd::BLACKJACK_DEAL,
                bj::Event::Reveal(_) => snd::BLACKJACK_FLIP,
                bj::Event::Settled { net, .. } if *net > 0 => snd::BLACKJACK_WIN,
                bj::Event::Settled { net, .. } if *net < 0 => snd::BLACKJACK_LOSE,
                _ => continue,
            };
            self.sounds.push((at, id));
            at += CARD_GAP;
        }
    }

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
        let (casino_id, min_bet, max_bet, min_winnings, kind) = if let Some(r) = (!g.blackjack_requests.is_empty()).then(|| g.blackjack_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, 0, 0)
        } else if let Some(r) = (!g.roulette_requests.is_empty()).then(|| g.roulette_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.min_winnings, 1)
        } else if let Some(r) = (!g.slots_requests.is_empty()).then(|| g.slots_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.min_winnings, 2)
        } else {
            return None;
        };
        let def = g.data.casinos.get(&casino_id).cloned().unwrap_or_default();
        let chip = casino::chip(g, casino_id);
        let chips = chip.and_then(|c| g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.count(c))).unwrap_or(0).max(0) as u32;
        let max = casino::max_winnings(g, casino_id, 0);
        let name = if def.name.trim().is_empty() { g.data.name(casino_id) } else { def.name.clone() };
        // The refusals in the original's order [fnv_decomp: SlotMachineMenu::Create
        // 0x007c0a40, RouletteMenu::Create 0x007bbe20].
        if let Some(left) = shut_for() {
            let why = [
                "The dealer is taking a minute to swap out the decks as an anti-cheating measure.",
                "The croupier is taking a minute to check the wheel for bias as an anti-cheating measure.",
                "This machine appears to be taking a minute to reset itself as an anti-cheating measure.",
            ][kind];
            return Some(Err(format!("{{{why}}} {{Time Remaining:}} {left}")));
        }
        if let Err(c) = casino::opening(g, casino_id, if chips < min_bet.max(1) { 0 } else { chips }, max) {
            return Some(Err(casino::closed_line(c)));
        }
        if min_winnings > 0 && g.player.casino_earnings.get(&casino_id).copied().unwrap_or(0) < i64::from(min_winnings) {
            return Some(Err("You have not won enough at this casino to play this game.".into()));
        }
        let luck = g.actor_value_now(FormId::PLAYER_REF, 11) as i32;
        let chip_name = chip.map_or(String::new(), |c| g.world.forms.get(c).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(c)));
        let seed = (g.time * 1000.0) as u64 ^ casino_id.0 as u64;
        let rng = ChaCha8Rng::seed_from_u64(seed);
        let (min_bet, max_bet) = (min_bet.max(1), max_bet.max(min_bet.max(1)));
        let kind = match kind {
            0 => {
                let rules = bj::Rules { min_bet, max_bet, payout: if def.payout > 0.0 { def.payout } else { 1.5 }, stay_soft17: def.stay_soft17 };
                let table_rng = ChaCha8Rng::seed_from_u64(seed.rotate_left(17));
                let mut t = bj::Table::new(rules, def.decks.max(1), def.shuffle_share, table_rng);
                t.luck = luck;
                Kind::Blackjack(t)
            }
            1 => Kind::Roulette { table: rl::Table::new(min_bet, max_bet), point: "B10".into(), last: None },
            _ => Kind::Slots { limits: sl::Limits::new(min_bet, max_bet), reel: sl::reel(&def.reel_stops), stops: [0; sl::REELS], win: None, list: false },
        };
        let sounds = if matches!(kind, Kind::Slots { .. }) { vec![(0.0, snd::SLOTS_ACTIVATE)] } else { Vec::new() };
        Some(Ok(CasinoSession { casino: casino_id.0, name, chip: chip.map_or(0, |c| c.0), chip_name, brought: chips, max_winnings: max, min_bet, luck, turning: 0.0, coming: None, paid: None, raises: 0, sounds, bet: min_bet, kind, msg: String::new(), back: tables::back_of(def.back_texture.as_deref().unwrap_or("")), rng }))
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

    /// The game closes: what the player came out with against what they brought, and the ban
    /// if it came to that [fnv_decomp: SlotMachineMenu::DoIdle 0x007c2c70, case 7]. A new
    /// winnings level starts the casino's quest.
    fn casino_leave(&mut self, s: &CasinoSession, level: bool) -> Step {
        *CLOSED.lock().unwrap_or_else(|p| p.into_inner()) = (Some(Instant::now()), false);
        let chips = self.casino_chips(s) as i64;
        let mut lines = Vec::new();
        let GameLayer::Running(g, ..) = self else { return Step::Leave(lines) };
        if level {
            crate::info!("Casino: a new winnings level at {}: its quest starts", s.name);
            casino::start_comps(g, FormId(s.casino));
        }
        let diff = chips - s.brought as i64;
        if diff != 0 {
            let words = if diff > 0 { "{added}" } else { "{removed}" };
            lines.push((format!("{} {}{{(s)}} {words}", diff.abs(), s.chip_name), if diff > 0 { Face::Neutral } else { Face::Sad }));
        }
        if casino::opening(g, FormId(s.casino), 1, s.max_winnings) == Err(casino::Closed::Banned) {
            lines.push(("You have been banned from gambling at this casino.".into(), Face::Glad));
        } else if chips < i64::from(s.min_bet) {
            lines.push(("You must purchase chips before you can play this game.".into(), Face::Neutral));
        }
        Step::Leave(lines)
    }

    /// A round's net into the player's chips and the casino's earnings; whether that is a new
    /// winnings level, which closes the game.
    fn casino_settle(&mut self, s: &CasinoSession, net: i64) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let before = g.player.casino_levels.get(&FormId(s.casino)).copied().unwrap_or(0);
        let chip = FormId(s.chip);
        if net > 0 {
            let _ = g.world.add_item(FormId::PLAYER_REF, chip, net as i32);
        } else if net < 0 {
            let _ = g.world.remove_item(FormId::PLAYER_REF, chip, (-net) as i32);
        }
        casino::add_earnings(g, FormId(s.casino), net, s.max_winnings);
        g.player.casino_levels.get(&FormId(s.casino)).copied().unwrap_or(0) > before
    }

    /// One frame's presses at the table (`left`/`right` … the pad's, `l`/`r` the shoulders).
    #[allow(clippy::too_many_arguments)]
    pub fn casino_input(&mut self, s: &mut CasinoSession, up: bool, down: bool, left: bool, right: bool, cross: bool, square: bool, triangle: bool, l: bool, r: bool, circle: bool, dt: f32) -> Step {
        let chips = self.casino_chips(s);
        let mut net: Option<i64> = None;
        // The reels and the wheel take no presses while they turn.
        if s.coming.is_some() {
            s.turning = (s.turning - dt).max(0.0);
            if s.turning > 0.0 {
                return Step::Stay;
            }
            if let Some(end) = s.coming.take() {
                s.msg = end.msg;
                s.sound(end.sound);
                s.paid = Some(end.net.max(0) as u32);
                if self.casino_settle(s, end.net) {
                    return self.casino_leave(s, true);
                }
                let chips = self.casino_chips(s);
                if chips < s.min_bet {
                    return self.casino_leave(s, false);
                }
                // The slots keep the bet the chips still cover; the wheel's goes back to the
                // least (RouletteMenu::DoIdle 0x007bd2a0).
                s.bet = if matches!(s.kind, Kind::Slots { .. }) && s.bet <= chips { s.bet } else { s.min_bet };
            }
            return Step::Stay;
        }
        match &mut s.kind {
            Kind::Blackjack(t) => {
                use bj::{Action, Phase};
                let playing = t.phase == Phase::Playing;
                let mut dealt = Vec::new();
                if circle && !playing {
                    return self.casino_leave(s, false);
                }
                if !playing {
                    if left || right || triangle {
                        s.bet = if triangle { t.clamp_bet(u32::MAX, chips) } else { t.step_bet(s.bet, right, chips) };
                        s.sounds.push((0.0, if left { snd::BLACKJACK_BET_DOWN } else { snd::BLACKJACK_BET_UP }));
                    }
                    if cross {
                        s.bet = t.clamp_bet(s.bet, chips);
                        match t.deal(s.bet, chips) {
                            Ok(ev) => {
                                self.casino_played(fnv_game::misc_stats::BLACKJACK_GAMES_PLAYED);
                                s.msg = String::new();
                                net = settled(&ev);
                                dealt = ev;
                            }
                            Err(e) => {
                                crate::info!("Blackjack: no deal ({e:?})");
                                s.msg = "That bet cannot be made.".into();
                            }
                        }
                    }
                } else {
                    // Doubling and splitting take the bet again from the chips not staked.
                    let free = chips.saturating_sub(t.staked());
                    let legal = t.legal(free);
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
                        match t.act(a, free) {
                            Ok(ev) => {
                                net = settled(&ev);
                                dealt = ev;
                            }
                            Err(e) => {
                                crate::info!("Blackjack: {e:?}");
                                s.msg = "That cannot be done now.".into();
                            }
                        }
                    }
                }
                if let Some(n) = net {
                    s.msg = if n == 0 { "Push".into() } else { result_words(n, t.lucky, t.unlucky) };
                }
                s.card_sounds(&dealt);
            }
            Kind::Roulette { table, point, last } => {
                // Bets still on the table go back with the player.
                if circle {
                    return self.casino_leave(s, false);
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
                    s.bet = table.step_bet(s.bet, r, chips);
                    s.sounds.push((0.0, if r { snd::ROULETTE_BET_UP } else { snd::ROULETTE_BET_DOWN }));
                }
                if cross {
                    match table.place(point, s.bet, chips) {
                        Ok(on) => {
                            s.msg = format!("{}   [{on}]", spot_words(point));
                            s.bet = table.clamp_bet(s.bet, chips);
                            s.paid = None;
                            s.sounds.push((0.0, snd::ROULETTE_VALID));
                        }
                        Err(e) => {
                            crate::info!("Roulette: not placed ({e:?})");
                            s.sounds.push((0.0, snd::ROULETTE_INVALID));
                            s.msg = "That bet cannot be made.".into();
                        }
                    }
                }
                if square {
                    if let Ok(back) = table.remove(point) {
                        s.msg = format!("{}   [-{back}]", spot_words(point));
                        s.bet = table.clamp_bet(s.bet, chips);
                    }
                }
                if triangle && table.total() > 0 {
                    let pocket = rl::spin(&mut s.rng);
                    let (_, n) = table.settle(pocket);
                    self.casino_played(fnv_game::misc_stats::ROULETTE_GAMES_PLAYED);
                    *last = Some(pocket);
                    let colour = rl::colour(pocket).name().to_lowercase();
                    // Lucky from a Luck of 6 on (RouletteMenu::DoIdle 0x007bd2a0).
                    let words = result_words(n, s.luck > 5, false);
                    let words = if words.contains('{') { words } else { format!("{{{words}}}") };
                    s.coming = Some(Round { net: n, msg: format!("{} {{{colour}}}: {words}", rl::pocket_name(pocket)), sound: if n > 0 { snd::ROULETTE_WIN } else { 0 } });
                    s.turning = WHEEL_TIME;
                    s.paid = None;
                    s.msg.clear();
                    s.sounds.push((0.0, snd::ROULETTE_SPIN));
                }
            }
            Kind::Slots { limits, reel, stops, win, list } => {
                if *list {
                    *list = !(circle || square || cross);
                    return Step::Stay;
                }
                if circle {
                    return self.casino_leave(s, false);
                }
                if square {
                    *list = true;
                    return Step::Stay;
                }
                if left || right || triangle {
                    s.bet = if triangle { limits.clamp(u32::MAX, chips) } else { limits.step(s.bet, right, chips) };
                    s.sounds.push((0.0, if left { snd::SLOTS_BET_DOWN } else { snd::SLOTS_BET_UP[s.raises % 3] }));
                    s.raises = if left { 0 } else { s.raises + 1 };
                }
                if cross {
                    s.bet = limits.clamp(s.bet, chips);
                    self.casino_played(fnv_game::misc_stats::SLOTS_GAMES_PLAYED);
                    let lucky;
                    (*stops, lucky) = sl::spin(&mut s.rng, s.luck);
                    let line = stops.map(|k| reel.get(k).copied().unwrap_or(sl::BLANK));
                    let m = sl::multiple(line);
                    *win = Some(m);
                    // A win adds to the bet, a loss takes it (SlotMachineMenu::DoIdle 0x007c2c70).
                    let n = if m > 0 { i64::from(s.bet) * i64::from(m) } else { -i64::from(s.bet) };
                    let cherries = line.iter().filter(|&&k| k == sl::W).count();
                    let sound = match cherries {
                        _ if m == 0 => snd::SLOTS_LOSE,
                        1 => snd::SLOTS_WIN_SMALL,
                        2 => snd::SLOTS_WIN_MED,
                        _ => snd::SLOTS_JACKPOT,
                    };
                    s.coming = Some(Round { net: n, msg: result_words(n, lucky, s.luck < 5), sound });
                    s.turning = REEL_TIME + REEL_LAG * (sl::REELS - 1) as f32;
                    s.msg.clear();
                    s.raises = 0;
                    s.sounds.push((0.0, snd::SLOTS_LEVER));
                }
            }
        }
        if let Some(n) = net {
            crate::info!("Casino: {} ({n:+})", s.msg);
            if self.casino_settle(s, n) {
                return self.casino_leave(s, true);
            }
            let chips = self.casino_chips(s);
            if chips < s.min_bet {
                return self.casino_leave(s, false);
            }
            s.bet = s.bet.min(chips);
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
    let mut info = vec![(ui.own("Current Bet:"), s.bet.to_string())];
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
                let l = t.legal(chips.saturating_sub(t.staked()));
                let mut h = vec![("Hit", Pad::Cross, l.allows(Action::Hit)), ("Stay", Pad::Square, l.allows(Action::Stay)), ("Double", Pad::Triangle, l.allows(Action::Double)), ("Split", Pad::L, l.allows(Action::Split)), ("Surrender", Pad::R, l.allows(Action::Surrender))];
                h.retain(|r| r.2 || matches!(r.1, Pad::Cross | Pad::Square));
                h
            } else {
                vec![("Deal", Pad::Cross, true), ("Bet", Pad::Sides, true), ("Bet Max", Pad::Triangle, true), ("Exit", Pad::Circle, true)]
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
            info.push((ui.own("Total Bet:"), table.total().to_string()));
            if let Some(paid) = s.paid {
                info.push((ui.own("Payout"), paid.to_string()));
            }
            // The wheel's pockets go past, slower and slower, up to the one the ball is in.
            let shown = last.map(|p| {
                let at = rl::WHEEL_STRIP.iter().position(|&x| x == p).unwrap_or(0);
                let to_go = (s.turning * s.turning * 9.0) as usize;
                rl::WHEEL_STRIP[(at + to_go) % rl::WHEEL_STRIP.len()]
            });
            if let Some(p) = &shown {
                let c = match rl::colour(*p) {
                    rl::Colour::Red => [0.6, 0.07, 0.05, 1.0],
                    rl::Colour::Black => [0.05, 0.05, 0.05, 1.0],
                    rl::Colour::Green => [0.05, 0.4, 0.12, 1.0],
                };
                ui.rect(20.0, 8.0, 52.0, 34.0, c);
                tables::frame(ui, 20.0, 8.0, 52.0, 34.0);
                ui.text(3, 46.0, 13.0, 1.1, [1.0; 4], Align::Center, &rl::pocket_name(*p));
            }
            let any = table.total() > 0 && s.coming.is_none();
            hints = vec![("Place Bet", Pad::Cross, true), ("Remove Bet", Pad::Square, table.on(point) > 0), ("Spin", Pad::Triangle, any), ("Decrease Bet", Pad::L, true), ("Increase Bet", Pad::R, true), ("Exit", Pad::Circle, s.coming.is_none())];
        }
        Kind::Slots { reel, stops, win, list, .. } => {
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
                // Each reel stops after the one before it; while it turns its symbols run down
                // the window, four bands drawn so that none is missing at its edge.
                let left = if s.coming.is_some() { (s.turning - REEL_LAG * (sl::REELS - 1 - k) as f32).max(0.0) } else { 0.0 };
                let run = left * 16.0;
                let (whole, part) = (run as usize, run.fract());
                for row in 0..4usize {
                    let sym = reel.get((stop + 2 * n + row - 1 + n - whole % n) % n).copied().unwrap_or(sl::BLANK) as usize;
                    let y = 113.0 + (row as f32 - part) * h;
                    let (top, bottom) = (y.max(113.0), (y + h).min(113.0 + 3.0 * h));
                    if bottom <= top {
                        continue;
                    }
                    let light = if row == 1 && left == 0.0 { 1.0 } else { 0.42 };
                    let strip = [0.9 * light, 0.88 * light, 0.82 * light, 1.0];
                    if sym >= sl::SYMBOLS {
                        // Between two symbols the reel is bare.
                        ui.rect(x, top, w, bottom - top, strip);
                    } else if bottom - top >= h - 0.5 {
                        let name = ui.own(sl::NAMES.get(sym).copied().unwrap_or("?"));
                        art.symbol(ui, sym, &name, x, y, w, h, light);
                    } else {
                        art.symbol_part(ui, sym, x, y, w, h, light, [(top - y) / h, (bottom - y) / h]);
                    }
                }
                // The drum's curve: dark at the top and the bottom.
                for e in 0..5 {
                    let a = 0.5 * (1.0 - e as f32 / 5.0);
                    ui.rect(x, 113.0 + e as f32 * 9.0, w, 9.0, [0.0, 0.0, 0.0, a]);
                    ui.rect(x, 113.0 + 3.0 * h - (e + 1) as f32 * 9.0, w, 9.0, [0.0, 0.0, 0.0, a]);
                }
            }
            if s.coming.is_none() && win.is_some_and(|m| m > 0) {
                tables::frame(ui, 480.0 - 1.5 * w - 12.0, 113.0 + h, 3.0 * w + 24.0, h);
            }
            if *list {
                payout_list(ui, art);
            }
            let still = s.coming.is_none();
            hints = if *list {
                vec![("Close", Pad::Circle, true)]
            } else {
                vec![("Spin", Pad::Cross, still), ("Bet", Pad::Sides, still), ("Bet Max", Pad::Triangle, still), ("Payout List", Pad::Square, still), ("Exit", Pad::Circle, still)]
            };
        }
    }
    info.push((ui.own("Chips:"), chips.to_string()));
    info.push((format!("{} {}", s.name, ui.own("Earnings:")), earned.to_string()));
    tables::info_box(ui, &info);
    tables::buttons(ui, &hints);
    tables::news(ui, &news);
}

/// What each line wins, times the bet, over the machine (the payout screen of
/// `NV_SlotMachine-Minigame.NIF`, with what the game pays).
fn payout_list(ui: &mut Ui, art: &TableArt) {
    ui.rect(236.0, 40.0, 488.0, 372.0, [0.0, 0.0, 0.0, 0.92]);
    tables::frame(ui, 236.0, 40.0, 488.0, 372.0);
    let title = ui.own("Payout List");
    ui.text(7, 480.0, 48.0, 1.0, AMBER, Align::Center, &title);
    for (k, (line, pays)) in sl::payout_rows().iter().enumerate() {
        let y = 84.0 + 35.5 * k as f32;
        for (j, &sym) in line.iter().enumerate() {
            let name = ui.own(sl::NAMES.get(sym as usize).copied().unwrap_or("?"));
            art.symbol(ui, sym as usize, &name, 270.0 + 72.0 * j as f32, y, 64.0, 32.0, 1.0);
        }
        ui.text(7, 690.0, y + 3.0, 1.0, AMBER, Align::Right, &format!("x{pays}"));
    }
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
