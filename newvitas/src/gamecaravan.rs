//! Caravan, the card game, from NVForever's rules (`fnv_game::caravan`; NVForever
//! docs/spec-notes/caravan.md): a dialogue line's ShowCaravanMenu asks for it, the player
//! bets against the speaker, plays three caravans against theirs with a hand of eight, and
//! the pot goes to the winner (the record, the statistics and the caps in NVForever's game).
//!
//! Made for the Vita's pad: the bet screen, the deck builder (the cards owned in a grid, X
//! adds or takes one out, at least 30 in the deck), the game and the results, as the original's.
//! Each side bets its caps and its NCR dollars and Legion coins at their value (the ante is
//! paid in caps first, then the least valued notes, the change in caps), the help messages come
//! up once each over the screen they explain, and a card is put down by choosing it and then
//! stepping through the places it can go.

use crate::gamelayer::GameLayer;
use fnv_game::caravan::{self as car, Bet, Card, End, Event, Game as Table, Help, Move, Phase, Rank, Record, Suit, CAPS, MIN_DECK, OPPONENT, PLAYER, TRACKS};
use nvv_game::caravan::{page_start, pay_plan, step_cursor, Payment, Purse, CURRENCY};
use nvv_game::menus::Pad;
use nvv_game::uisounds as snd;
use nvv_game::tables::{self, TableArt};
use fnv_sim::FormId;
use nvv_render::ui::{Align, Ui, AMBER};
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;

/// Seconds the opponent takes over a move.
const THINK: f32 = 1.0;

/// The deck builder's grid: cards across and rows down a page.
const DECK_COLS: usize = 8;
const DECK_ROWS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Bet,
    Deck,
    Play,
    Results,
}

/// What the pad is doing in the game.
#[derive(Clone, PartialEq, Debug)]
pub enum Pick {
    /// Choosing a card of the hand.
    Hand,
    /// Stepping through the places the chosen card can go (the legal moves, the one shown).
    Target(Vec<Move>, usize),
    /// Choosing a caravan of the player's own to throw away.
    Track(usize),
}

pub struct CaravanSession {
    pub opponent: u32,
    pub name: String,
    pub stage: Stage,
    pub bet: Bet,
    /// Every game against anyone together (`CaravanState::total`).
    pub record: Record,
    /// The sounds since the last frame.
    pub sounds: Vec<u32>,
    pub game: Option<Table>,
    pub hand: usize,
    pub pick: Pick,
    pub status: String,
    forfeit_armed: bool,
    /// The deck builder: the cards owned (each once) and the cursor on them.
    owned: Vec<FormId>,
    owned_cards: Vec<Card>,
    cursor: usize,
    /// A help message up over the screen (title, text), and the next one to show.
    pub help: Option<(String, String)>,
    pending_help: Option<Help>,
    think: f32,
    staked: bool,
    settled: bool,
    skill: f32,
    opp_deck: Vec<Card>,
    player_deck: Vec<FormId>,
    stock: Option<FormId>,
    rng: ChaCha8Rng,
}


/// The caps and currency `holders` carry (an actor and its merchant container).
fn purse_of(g: &mut fnv_game::Game<'static>, holders: &[FormId]) -> Purse {
    let mut count = |g: &mut fnv_game::Game<'static>, h: FormId, i: FormId| g.world.item_count(h, i).unwrap_or(0).max(0) as u32;
    let caps = holders.iter().map(|&h| count(g, h, CAPS)).sum();
    let mut notes = Vec::new();
    for c in CURRENCY {
        let n: u32 = holders.iter().map(|&h| count(g, h, c)).sum();
        let v = g.world.forms.item(c).and_then(|it| it.worth()).unwrap_or(0).max(0) as u32;
        if n > 0 && v > 0 {
            notes.push((c, n, v));
        }
    }
    Purse { caps, notes }
}

/// Takes `amount` from `holders` (in that order) by `pay_plan`; the change in caps goes to the
/// first. What was paid back for the log.
fn pay(g: &mut fnv_game::Game<'static>, holders: &[FormId], amount: u32) -> Payment {
    let plan = pay_plan(&purse_of(g, holders), amount);
    let mut take = |g: &mut fnv_game::Game<'static>, item: FormId, mut n: u32| {
        for &h in holders {
            let have = g.world.item_count(h, item).unwrap_or(0).max(0) as u32;
            let k = have.min(n);
            if k > 0 {
                let _ = g.world.remove_item(h, item, k as i32);
                n -= k;
            }
        }
    };
    take(g, CAPS, plan.caps);
    for &(id, n) in &plan.notes {
        take(g, id, n);
    }
    if plan.change > 0 {
        if let Some(&first) = holders.first() {
            let _ = g.world.add_item(first, CAPS, plan.change as i32);
        }
    }
    plan
}

impl GameLayer {
    /// A Caravan game a dialogue asked for, opened (or why not, as a line).
    pub fn take_caravan(&mut self) -> Option<Result<CaravanSession, String>> {
        let req = {
            let g = self.game_mut()?;
            if g.caravan_requests.is_empty() {
                return None;
            }
            g.caravan_requests.remove(0)
        };
        let name = self.ref_name(req.opponent.0);
        let g = self.game_mut()?;
        let Some(def) = g.data.caravan_decks.get(&req.deck).cloned() else {
            return Some(Err(format!("{name} has no Caravan deck.")));
        };
        let owned = car::owned(g);
        if owned.len() < MIN_DECK {
            return Some(Err("You must have at least 30 cards to play Caravan.".into()));
        }
        let mut rng = ChaCha8Rng::seed_from_u64((g.time * 1000.0) as u64 ^ u64::from(req.opponent.0));
        let opp_deck = car::cards_of(g, &def.cards);
        if opp_deck.len() < MIN_DECK.min(10) {
            return Some(Err(format!("{name} has no cards to play with.")));
        }
        let skill = car::skill(&opp_deck);
        // The deck: the one last built, else a random one (kept for the next game).
        let mut deck = car::saved_deck(g);
        if deck.len() < MIN_DECK {
            deck = car::randomize(&owned, &mut rng);
            g.player.caravan.deck = deck.clone();
        }
        let stock = g.world.placed.get(req.opponent).and_then(|p| p.merchant_container);
        let funds = purse_of(g, &[FormId::PLAYER_REF]).worth();
        let opp_holders: Vec<FormId> = std::iter::once(req.opponent).chain(stock).collect();
        let opp_funds = purse_of(g, &opp_holders).worth();
        let barter = g.actor_value_now(FormId::PLAYER_REF, 32) as f32;
        let bet = Bet::new(funds, opp_funds, req.max_bet_share).with_barter(req.max_bet_share, barter);
        let record = g.player.caravan.total();
        g.open_menu(car::MENU_CODE);
        let help = car::first_help(g, Help::Betting);
        crate::info!("Caravan: against {name} ({}): its deck {} cards (skill {skill:.2}), yours {} of {} owned; bid {} of {opp_funds} caps, you have {funds}", req.opponent, opp_deck.len(), deck.len(), owned.len(), bet.bid);
        Some(Ok(CaravanSession {
            opponent: req.opponent.0,
            name,
            stage: Stage::Bet,
            bet,
            record,
            sounds: vec![snd::CARAVAN_START],
            game: None,
            hand: 0,
            pick: Pick::Hand,
            status: String::new(),
            forfeit_armed: false,
            owned: Vec::new(),
            owned_cards: Vec::new(),
            cursor: 0,
            help,
            pending_help: None,
            think: THINK,
            staked: false,
            settled: false,
            skill,
            opp_deck,
            player_deck: deck,
            stock,
            rng,
        }))
    }

    /// What the player can bet now: caps and the NCR dollars and Legion coins at their value.
    pub fn caravan_caps(&mut self) -> u32 {
        let Some(g) = self.game_mut() else { return 0 };
        purse_of(g, &[FormId::PLAYER_REF]).worth()
    }

    /// The help message `which` comes up over the screen, the first time only.
    fn caravan_help(&mut self, s: &mut CaravanSession, which: Help) {
        if let Some(g) = self.game_mut() {
            if let Some(h) = car::first_help(g, which) {
                s.help = Some(h);
            }
        }
    }

    /// The bet is taken: the deck builder opens with the cards owned.
    fn caravan_deck(&mut self, s: &mut CaravanSession) {
        let Some(g) = self.game_mut() else { return };
        s.owned = car::owned(g);
        s.owned_cards = car::cards_of(g, &s.owned);
        s.player_deck.retain(|d| s.owned.contains(d));
        s.cursor = 0;
        s.stage = Stage::Deck;
        crate::info!("Caravan: the deck builder: {} cards owned, {} in the deck", s.owned.len(), s.player_deck.len());
        self.caravan_help(s, Help::Deck);
    }

    /// The game begins: the ante leaves the player's purse, the deck is kept, the cards are dealt.
    fn caravan_begin(&mut self, s: &mut CaravanSession) {
        let Some(g) = self.game_mut() else { return };
        let ante = s.bet.ante;
        g.player.caravan.deck = s.player_deck.clone();
        if ante > 0 {
            let paid = pay(g, &[FormId::PLAYER_REF], ante);
            crate::info!("Caravan: the ante {ante} paid with {} caps, {} kinds of notes or coins (change {})", paid.caps, paid.notes.len(), paid.change);
        }
        let mine = car::cards_of(g, &s.player_deck);
        s.game = Some(Table::new(mine, s.opp_deck.clone(), &mut s.rng));
        s.stage = Stage::Play;
        s.staked = true;
        s.sounds.push(snd::CARAVAN_FUNDS);
        s.think = THINK;
        s.hand = 0;
        s.pick = Pick::Hand;
        s.status = String::new();
        crate::info!("Caravan: game {} against {}: ante {ante}", s.record.won + s.record.lost + 1, s.name);
        self.caravan_help(s, Help::Starting);
    }

    /// The pot to the winner, the record and the statistics [NVForever caravan.md §3, §7].
    fn caravan_settle(&mut self, s: &mut CaravanSession, winner: usize, end: End) {
        if s.settled {
            return;
        }
        s.settled = true;
        let ante = s.bet.ante;
        let opponent = FormId(s.opponent);
        let Some(g) = self.game_mut() else { return };
        if winner == PLAYER {
            let _ = g.world.add_item(FormId::PLAYER_REF, CAPS, (ante * 2) as i32);
            // The opponent's ante: its merchant container's first, then its own (caps, then the
            // notes and coins it holds).
            let holders: Vec<FormId> = s.stock.into_iter().chain(std::iter::once(opponent)).collect();
            pay(g, &holders, ante);
        } else {
            let _ = g.world.add_item(s.stock.unwrap_or(opponent), CAPS, ante as i32);
        }
        let mut record = g.player.caravan.records.get(&opponent).copied().unwrap_or_default();
        if winner == PLAYER {
            record.won += 1;
            record.winnings += u64::from(ante);
            record.biggest_pot = record.biggest_pot.max(ante);
            g.count_stat(fnv_game::misc_stats::CARAVAN_GAMES_WON, 1.0);
        } else {
            record.lost += 1;
            record.losses += u64::from(ante);
            g.count_stat(fnv_game::misc_stats::CARAVAN_GAMES_LOST, 1.0);
        }
        g.player.caravan.records.insert(opponent, record);
        s.record = g.player.caravan.total();
        s.sounds.push(if winner == PLAYER { snd::CARAVAN_WIN } else { snd::CARAVAN_LOSE });
        s.stage = Stage::Results;
        s.pick = Pick::Hand;
        let _ = end;
        s.status = if winner == PLAYER { format!("{{You win!}} +{ante}") } else { format!("{{You Lose!}} -{ante}") };
        crate::info!("Caravan: {} wins ({end:?}); ante {ante}; record {}/{} against {}, net {}", if winner == PLAYER { "the player" } else { s.name.as_str() }, record.won, record.lost, s.name, record.net());
    }

    /// The screen closes: a game left in the middle is forfeited; the menu is let go.
    pub fn caravan_close(&mut self, s: &mut CaravanSession) {
        if s.staked && !s.settled {
            if let Some(t) = s.game.as_mut() {
                t.forfeit(PLAYER);
            }
            self.caravan_settle(s, OPPONENT, End::Forfeit);
        }
        if let Some(g) = self.game_mut() {
            if g.menu == Some(car::MENU_CODE) {
                g.close_menu();
            }
        }
        crate::info!("Caravan: closed against {}: record {}/{}, net {}", s.name, s.record.won, s.record.lost, s.record.net());
    }

    /// One move made (by the player or the opponent): what it did, and the winner if it
    /// ended the game.
    fn caravan_apply(s: &mut CaravanSession, by: usize, m: Move) -> Option<(usize, End)> {
        let who = if by == PLAYER { "{You}" } else { s.name.as_str() }.to_string();
        let t = s.game.as_mut()?;
        match t.apply(by, m) {
            Ok(events) => {
                s.sounds.push(match m {
                    Move::Play { .. } => snd::CARAVAN_PLACED,
                    _ => snd::CARAVAN_REMOVE,
                });
                let mut over = None;
                let mut line = String::new();
                for e in events {
                    match e {
                        Event::Played { card, side, track, .. } => line = format!("{who}: {}, {{{} caravan %d.|{}}}", card_words(&card), if side == PLAYER { "your" } else { "their" }, track + 1),
                        Event::Discarded { .. } => line = format!("{who}: {{a card discarded.}}"),
                        Event::TrackDiscarded { track, .. } => line = format!("{who}: {{caravan %d thrown away.|{}}}", track + 1),
                        Event::Removed { cards, .. } => line += &format!(" {{Cards taken off: %d.|{}}}", cards.len()),
                        Event::OpeningOver => {
                            line += " {The opening is over.}";
                            s.pending_help = Some(Help::War);
                        }
                        Event::Over { winner, end } => over = Some((winner, end)),
                        Event::Drew { .. } => {}
                    }
                }
                if !line.is_empty() {
                    s.status = line;
                }
                over
            }
            Err(e) => {
                s.sounds.push(snd::CARAVAN_INVALID);
                s.status = "That cannot be done now.".into();
                crate::info!("Caravan: not allowed ({e:?})");
                None
            }
        }
    }

    /// One frame at the table; true when the player leaves.
    #[allow(clippy::too_many_arguments)]
    pub fn caravan_input(&mut self, s: &mut CaravanSession, dt: f32, pad: [bool; 4], cross: bool, square: bool, triangle: bool, circle: bool) -> bool {
        let [mut left, mut right, up, down] = pad;
        // A help message is read first: X or O puts it away.
        if let Some(h) = s.pending_help.take() {
            self.caravan_help(s, h);
        }
        if s.help.is_some() {
            if cross || circle {
                s.help = None;
            }
            return false;
        }
        if left || right || up || down {
            s.sounds.push(match s.stage {
                Stage::Play if s.pick == Pick::Hand => snd::CARAVAN_SWITCH_CARD,
                Stage::Play => snd::CARAVAN_TOGGLE_TRACK,
                _ => snd::CARAVAN_NAVIGATE,
            });
        }
        if s.stage == Stage::Play {
            left |= up;
            right |= down;
        }
        match s.stage {
            Stage::Bet => {
                if circle {
                    return true;
                }
                if square && s.bet.auto_match() {
                    s.sounds.push(snd::CARAVAN_FUNDS);
                }
                // The raise by ones, or by tens up and down.
                let by = right as i32 - left as i32 + 10 * (up as i32 - down as i32);
                if by != 0 {
                    s.bet.raise(by);
                }
                if cross && s.bet.can_accept() {
                    self.caravan_deck(s);
                }
                false
            }
            Stage::Deck => {
                if circle {
                    s.stage = Stage::Bet;
                    return false;
                }
                let total = s.owned.len();
                let dx = right as i32 - left as i32;
                let dy = down as i32 - up as i32;
                if (dx != 0 || dy != 0) && total > 0 {
                    s.cursor = step_cursor(s.cursor, dx, dy, DECK_COLS, total);
                }
                if cross {
                    s.sounds.push(snd::CARAVAN_ADD_REMOVE);
                    if let Some(&f) = s.owned.get(s.cursor) {
                        if s.player_deck.contains(&f) {
                            s.player_deck.retain(|&d| d != f);
                        } else {
                            s.player_deck.push(f);
                            s.cursor = step_cursor(s.cursor, 1, 0, DECK_COLS, total);
                        }
                    }
                }
                if square {
                    s.player_deck = car::randomize(&s.owned, &mut s.rng);
                    s.sounds.push(snd::CARAVAN_CHANGE_DECK);
                    s.status = format!("{{Cards in Deck:}} {}", s.player_deck.len());
                }
                if triangle {
                    if s.player_deck.len() < MIN_DECK {
                        s.status = "You must have at least 30 cards to play Caravan.".to_string();
                    } else {
                        s.status.clear();
                        self.caravan_begin(s);
                    }
                }
                false
            }
            Stage::Results => cross || circle,
            Stage::Play => {
                let Some(t) = s.game.as_ref() else { return true };
                let turn = t.turn;
                if turn == OPPONENT && t.phase != Phase::Over {
                    s.think -= dt;
                    if s.think <= 0.0 {
                        s.think = THINK;
                        let m = car::choose(t, OPPONENT, s.skill, &mut s.rng);
                        let over = match m {
                            Some(m) => Self::caravan_apply(s, OPPONENT, m),
                            None => {
                                // Nothing to play: it gives up.
                                let t = s.game.as_mut().unwrap();
                                t.forfeit(OPPONENT);
                                Some((PLAYER, End::Forfeit))
                            }
                        };
                        if let Some((w, e)) = over {
                            self.caravan_settle(s, w, e);
                        }
                    }
                    // The player may still give up.
                    if circle {
                        self.caravan_forfeit_press(s);
                    }
                    return false;
                }
                if circle {
                    // Back to the hand from placing a card; from the hand, out of the game.
                    if s.pick != Pick::Hand {
                        s.pick = Pick::Hand;
                    } else {
                        self.caravan_forfeit_press(s);
                    }
                    return false;
                }
                // Any other button takes the question back (not merely the next frame: the
                // game could not be left on the player's own turn).
                if s.forfeit_armed && (left || right || cross || square || triangle) {
                    s.forfeit_armed = false;
                    s.status.clear();
                }
                let Some(t) = s.game.as_ref() else { return true };
                let hand_n = t.sides[PLAYER].hand.len();
                if hand_n == 0 {
                    return false;
                }
                s.hand = s.hand.min(hand_n - 1);
                let step = |i: usize, n: usize, back: bool| if back { (i + n - 1) % n } else { (i + 1) % n };
                match s.pick.clone() {
                    Pick::Hand => {
                        if left || right {
                            s.hand = step(s.hand, hand_n, left);
                        }
                        if cross {
                            let targets: Vec<Move> = t.moves_for(PLAYER).into_iter().filter(|m| matches!(m, Move::Play { card, .. } if *card == s.hand)).collect();
                            if targets.is_empty() {
                                s.status = "That cannot be done now.".into();
                            } else {
                                s.pick = Pick::Target(targets, 0);
                                s.sounds.push(snd::CARAVAN_ADD_TO_TRACK);
                            }
                        } else if square {
                            let over = Self::caravan_apply(s, PLAYER, Move::Discard { card: s.hand });
                            if let Some((w, e)) = over {
                                self.caravan_settle(s, w, e);
                            }
                        } else if triangle {
                            let first = (0..TRACKS).find(|&k| t.legal(PLAYER, Move::DiscardTrack { track: k }).is_ok());
                            match first {
                                Some(k) => s.pick = Pick::Track(k),
                                None => s.status = "That cannot be done now.".into(),
                            }
                        }
                    }
                    Pick::Target(list, i) => {
                        let n = list.len().max(1);
                        if left || right {
                            s.pick = Pick::Target(list.clone(), step(i, n, left));
                        }
                        if cross {
                            let m = list[i.min(list.len() - 1)];
                            s.pick = Pick::Hand;
                            if let Some((w, e)) = Self::caravan_apply(s, PLAYER, m) {
                                self.caravan_settle(s, w, e);
                            }
                        }
                    }
                    Pick::Track(k) => {
                        if left || right {
                            let ok: Vec<usize> = (0..TRACKS).filter(|&x| t.legal(PLAYER, Move::DiscardTrack { track: x }).is_ok()).collect();
                            if let Some(p) = ok.iter().position(|&x| x == k) {
                                s.pick = Pick::Track(ok[step(p, ok.len(), left)]);
                            }
                        }
                        if cross {
                            s.pick = Pick::Hand;
                            if let Some((w, e)) = Self::caravan_apply(s, PLAYER, Move::DiscardTrack { track: k }) {
                                self.caravan_settle(s, w, e);
                            }
                        }
                    }
                }
                false
            }
        }
    }

    /// CIRCLE in the game: the first press asks, the second gives up.
    fn caravan_forfeit_press(&mut self, s: &mut CaravanSession) {
        if !s.forfeit_armed {
            s.forfeit_armed = true;
            s.status = "If you quit now, you will forfeit the money wagered. Are you sure you wish to forfeit this match?".into();
            return;
        }
        if let Some(t) = s.game.as_mut() {
            t.forfeit(PLAYER);
        }
        self.caravan_settle(s, OPPONENT, End::Forfeit);
    }
}

/// A card's place in the sheet of faces.
fn cell(c: &Card) -> usize {
    let suit = match c.suit {
        car::Suit::Clubs => 0,
        car::Suit::Diamonds => 1,
        car::Suit::Hearts => 2,
        car::Suit::Spades => 3,
        car::Suit::Joker => return tables::JOKER,
    };
    let rank = match c.rank {
        car::Rank::Num(n) => n as usize,
        car::Rank::Jack => 11,
        car::Rank::Queen => 12,
        car::Rank::King => 13,
        car::Rank::Joker => return tables::JOKER,
    };
    tables::card_cell(suit, rank)
}

/// A card's height to its width.
const TALL: f32 = 1.42;
/// The right-hand column: the pot and the record above, the news, the buttons below.
const SIDE_X: f32 = 690.0;

fn card(ui: &mut Ui, art: &TableArt, c: &Card, x: f32, y: f32, w: f32, light: f32) {
    art.card(ui, cell(c), &c.short(), x, y, w, w * TALL, light);
}

/// The news in the right-hand column, its lines broken to its width; where the next may start.
fn side_news(ui: &mut Ui, top: f32, line: &str) -> f32 {
    let line = ui.phrase(line);
    let lines = nvv_game::dialogue::wrap(ui, 3, 0.9, 960.0 - SIDE_X - 36.0, &line);
    for (k, l) in lines.iter().take(9).enumerate() {
        ui.text(3, 936.0, top + 22.0 * k as f32, 0.9, AMBER, Align::Right, l);
    }
    top + 22.0 * lines.len().min(9) as f32
}

/// Titles and figures down the right-hand column from its top, 45 of the interface's units
/// apart [documented: caravan_game_menu.xml].
fn side_info(ui: &mut Ui, rows: &[(String, String)]) {
    for (k, (title, figure)) in rows.iter().enumerate() {
        let y = 14.0 + 27.0 * k as f32;
        // A long title smaller, clear of its figure.
        let room = 936.0 - SIDE_X - 28.0 - ui.measure(3, 1.0, figure);
        let k = (room / ui.measure(3, 1.0, title.trim()).max(1.0)).min(1.0);
        ui.text(3, SIDE_X + 18.0, y + 9.0 * (1.0 - k), k, AMBER, Align::Left, title.trim());
        ui.text(3, 936.0, y, 1.0, AMBER, Align::Right, figure);
    }
}

fn side_shade(ui: &mut Ui) {
    for k in 0..4 {
        ui.rect(SIDE_X - 12.0 + 4.0 * k as f32, 0.0, 4.0, 544.0, [0.0, 0.0, 0.0, 0.15 + 0.15 * k as f32]);
    }
    ui.rect(SIDE_X + 4.0, 0.0, 960.0 - SIDE_X - 4.0, 544.0, [0.0, 0.0, 0.0, 0.74]);
}

/// A card in words, in braces for the screen's own language: "10 {of diamonds}".
fn card_words(c: &Card) -> String {
    let rank = match c.rank {
        Rank::Num(1) => "{Ace}".to_string(),
        Rank::Num(n) => n.to_string(),
        Rank::Jack => "{Jack}".into(),
        Rank::Queen => "{Queen}".into(),
        Rank::King => "{King}".into(),
        Rank::Joker => return "{Joker}".into(),
    };
    let suit = match c.suit {
        Suit::Hearts => " {of hearts}",
        Suit::Spades => " {of spades}",
        Suit::Diamonds => " {of diamonds}",
        Suit::Clubs => " {of clubs}",
        Suit::Joker => "",
    };
    rank + suit
}

/// A pile of cards face down.
fn pile(ui: &mut Ui, art: &TableArt, cards: usize, x: f32, y: f32, w: f32) {
    for k in 0..cards.div_ceil(12).min(4) {
        art.card(ui, tables::BACK, "", x - 2.0 * k as f32, y - 2.0 * k as f32, w, w * TALL, 1.0);
    }
}

/// The screen.
pub fn draw(ui: &mut Ui, art: &TableArt, s: &CaravanSession, caps: u32) {
    art.surface(ui, [0.2, 0.15, 0.1, 1.0], None);
    match s.stage {
        Stage::Bet => {
            pile(ui, art, s.opp_deck.len(), 430.0, 60.0, 100.0);
            pile(ui, art, s.player_deck.len().max(MIN_DECK), 430.0, 250.0, 100.0);
            tables::info_box(ui, &[(format!("{}:", s.name), s.bet.bid.to_string()), (ui.own("Current Ante:"), s.bet.ante.to_string()), (ui.own("Ante Pot:"), s.bet.pot().to_string()), (ui.own("Total Funds:"), caps.to_string())]);
            tables::buttons(ui, &[("Auto Match", Pad::Square, s.bet.can_match()), ("Raise", Pad::Sides, s.bet.can_raise()), ("Accept", Pad::Cross, s.bet.can_accept()), ("Exit", Pad::Circle, true)]);
            let line = ui.phrase(&s.status);
            tables::news(ui, &line);
        }
        Stage::Deck => {
            let in_deck = s.player_deck.len();
            let first = page_start(s.cursor, DECK_COLS, DECK_ROWS, s.owned.len());
            let (w, dx, dy) = (70.0, 81.0, 130.0);
            for k in 0..DECK_COLS * DECK_ROWS {
                let i = first + k;
                let Some(c) = s.owned_cards.get(i) else { break };
                let (x, y) = (28.0 + (k % DECK_COLS) as f32 * dx, 16.0 + (k / DECK_COLS) as f32 * dy);
                let used = s.owned.get(i).is_some_and(|f| s.player_deck.contains(f));
                card(ui, art, c, x, y, w, if used { 1.0 } else { 0.38 });
                if i == s.cursor {
                    tables::frame(ui, x, y, w, w * TALL);
                }
            }
            side_shade(ui);
            let pages = s.owned.len().div_ceil(DECK_COLS * DECK_ROWS).max(1);
            let rows = [(ui.own("Cards in Deck:"), format!("{in_deck}/{MIN_DECK}")), (ui.own("Total Cards:"), s.owned.len().to_string()), (String::new(), format!("{}/{pages}", first / (DECK_COLS * DECK_ROWS) + 1))];
            side_info(ui, &rows);
            if !s.status.is_empty() && !s.status.starts_with('{') {
                side_news(ui, 130.0, &s.status);
            }
            tables::buttons(ui, &[("Select Card", Pad::Cross, true), ("Random", Pad::Square, true), ("Play Caravan", Pad::Triangle, in_deck >= MIN_DECK), ("Back", Pad::Circle, true)]);
        }
        Stage::Results => {
            let r = &s.record;
            tables::info_box(ui, &[(ui.own("Win/Loss Totals:"), format!("{}/{}", r.won, r.lost)), (ui.own("Winnings to Date:"), r.winnings.to_string()), (ui.own("Losses to Date:"), r.losses.to_string()), (ui.own("Biggest Ante Pot Won:"), r.biggest_pot.to_string())]);
            tables::buttons(ui, &[("CONTINUE", Pad::Cross, true)]);
            let line = ui.phrase(&s.status);
            let k = 1.2 * (860.0 / ui.measure(7, 1.2, &line).max(1.0)).min(1.0);
            let w = ui.measure(7, k, &line);
            ui.rect(480.0 - w * 0.5 - 30.0, 150.0, w + 60.0, 70.0, [0.0, 0.0, 0.0, 0.72]);
            ui.text(7, 480.0, 164.0, k, AMBER, Align::Center, &line);
        }
        Stage::Play => {
            let Some(t) = s.game.as_ref() else { return };
            // The place the chosen card would go: its side, caravan and (a face card) card.
            let target = match &s.pick {
                Pick::Target(list, i) => list.get(*i).copied(),
                _ => None,
            };
            let aimed = match &s.pick {
                Pick::Track(k) => Some((PLAYER, *k, None)),
                _ => match target {
                    Some(Move::Play { side, track, on, .. }) => Some((side, track, on)),
                    _ => None,
                },
            };
            let w = 58.0;
            let h = w * TALL;
            let room = 178.0;
            for (side, base_y) in [(OPPONENT, 8.0f32), (PLAYER, 240.0f32)] {
                for k in 0..TRACKS {
                    let x = 64.0 + k as f32 * 206.0;
                    let c = &t.sides[side].caravans[k];
                    let here = aimed.filter(|&(sd, tk, _)| sd == side && tk == k).map(|a| a.2);
                    let next = matches!((&s.pick, here), (Pick::Target(..), Some(None)));
                    let n = c.cards.len() + next as usize;
                    let step = if n > 1 { ((room - h) / (n - 1) as f32).min(27.0) } else { 0.0 };
                    for (j, p) in c.cards.iter().enumerate() {
                        let y = base_y + step * j as f32;
                        card(ui, art, &p.card, x, y, w, 1.0);
                        // Its Jacks, Queens, Kings and Jokers beside it, each over the last.
                        let side_step = (92.0 / p.faces.len().max(1) as f32).min(24.0);
                        for (f, face) in p.faces.iter().enumerate() {
                            card(ui, art, face, x + side_step * (f + 1) as f32, y, w, 1.0);
                        }
                        if here == Some(Some(j)) {
                            tables::frame(ui, x, y, w + side_step * p.faces.len() as f32, h);
                        }
                    }
                    let last = base_y + step * n.saturating_sub(1) as f32;
                    if next {
                        ui.rect(x, last, w, h, [AMBER[0], AMBER[1], AMBER[2], 0.2]);
                        tables::frame(ui, x, last, w, h);
                    } else if here == Some(None) {
                        tables::frame(ui, x - 4.0, base_y - 4.0, w + 8.0, h + last - base_y + 8.0);
                    } else if c.cards.is_empty() {
                        for (rx, ry, rw, rh) in [(x, base_y, w, 1.0), (x, base_y + h, w, 1.0), (x, base_y, 1.0, h), (x + w, base_y, 1.0, h)] {
                            ui.rect(rx, ry, rw, rh, [AMBER[0], AMBER[1], AMBER[2], 0.45]);
                        }
                    }
                    // The caravan's worth beside it: bright when sold, red when overloaded,
                    // framed for the side that has the pair.
                    let col = if c.over() { [1.0, 0.3, 0.2, 1.0] } else if c.sold() { AMBER } else { [AMBER[0] * 0.75, AMBER[1] * 0.75, AMBER[2] * 0.75, 1.0] };
                    let (vx, vy) = (x - 52.0, if side == OPPONENT { 164.0 } else { 240.0 });
                    ui.rect(vx, vy, 44.0, 28.0, [0.0, 0.0, 0.0, 0.7]);
                    if t.track_winner(k) == Some(side) {
                        tables::frame(ui, vx, vy, 44.0, 28.0);
                    }
                    ui.text(3, vx + 22.0, vy + 2.0, 1.1, col, Align::Center, &c.value().to_string());
                }
            }
            // The hand along the bottom, the chosen card raised.
            let hand = &t.sides[PLAYER].hand;
            let (cw, n) = (74.0, hand.len().max(1) as f32);
            let step = ((SIDE_X - 44.0 - cw) / (n - 1.0).max(1.0)).min(80.0);
            let turn = t.turn == PLAYER;
            for (i, c) in hand.iter().enumerate() {
                let chosen = i == s.hand;
                let (x, y) = (20.0 + step * i as f32, if chosen { 424.0 } else { 438.0 });
                card(ui, art, c, x, y, cw, if turn { 1.0 } else { 0.6 });
                if chosen && turn {
                    tables::frame(ui, x, y, cw, cw * TALL);
                }
            }
            side_shade(ui);
            let rows = [(ui.own("Ante Pot:"), s.bet.pot().to_string()), (ui.own("Net Total:"), s.record.net().to_string()), (ui.own("Win/Loss:"), format!("{}/{}", s.record.won, s.record.lost)), (ui.own("Cards in Deck:"), t.sides[PLAYER].deck.len().to_string())];
            side_info(ui, &rows);
            // The opponent's own deck beside its caravans.
            ui.text(3, SIDE_X + 18.0, 122.0, 0.9, AMBER, Align::Left, &s.name);
            ui.text(3, 936.0, 122.0, 0.9, AMBER, Align::Right, &t.sides[OPPONENT].deck.len().to_string());
            let at = side_news(ui, 158.0, &s.status);
            if !turn && t.winner.is_none() {
                side_news(ui, at + 10.0, "Opponent's move");
            }
            let placing = !matches!(s.pick, Pick::Hand);
            tables::buttons(ui, &[(if placing { "Place Card" } else { "Select Card" }, Pad::Cross, turn), ("Discard Card", Pad::Square, turn && !t.sides[PLAYER].deck.is_empty()), ("Discard Track", Pad::Triangle, turn), (if placing { "Back" } else { "Forfeit Game" }, Pad::Circle, true)]);
        }
    }
    // A help message, once, over the screen it explains.
    if let Some((title, text)) = s.help.as_ref() {
        let close = ui.phrase("{Close}  X)");
        nvv_game::menus::draw_message(ui, title, text, &[&close], Some(0), None);
    }
}
