//! Slot machines at the casinos (docs/spec-notes/slots.md): the reels laid out from the
//! casino record's reel stops, a spin, the payline's payout as the machine's payout screen
//! lists it, and the bet's limits. The casino record, the player's earnings and the
//! winnings levels are `crate::casino`'s; the engine draws the menu (nvf-play `slots`).

use crate::game::Game;
use fnv_sim::FormId;
use rand_chacha::ChaCha8Rng;
use rand_core::RngCore;

/// The help message shown the first time the menu opens (slots.md §5) [observed:
/// FalloutNV.esm MESG `HelpSlots`, flags Message Box and Auto Display].
pub const HELP_MESSAGE: FormId = FormId(0x0017_2096);
/// The menu's code to scripts (slots.md §1) [documented: GECK wiki MenuMode /
/// `fnv_ui::value::MENU_CLASSES`, `SlotMachineMenu = 1080`].
pub const MENU_CODE: u16 = 1080;
/// Symbols on a reel: 1 to 6 and W [documented: GECK wiki GetCasinoReelStops].
pub const SYMBOLS: usize = 7;
/// The winning symbol W, the seventh (index 6) [documented: same page].
pub const W: u8 = 6;
/// What a reel shows between two symbols: nothing.
pub const BLANK: u8 = 7;
/// The stops of a reel a spin can come to rest on: each symbol and the blank after it, but for
/// the last blank [fnv_decomp: SlotMachineMenu::SetupActiveReels 0x007c16b0 (symbol `k` is
/// `2k`, the blank after it `2k + 1`), SelectSpinResults 0x007c56e0; the generator's upper
/// bound is not drawn, 0x00944480].
pub const STOPS: usize = 13;
/// Reels.
pub const REELS: usize = 3;
/// What three of each symbol 1 to 6 win, times the bet [fnv_decomp:
/// SlotMachineMenu::DoIdle 0x007c2c70].
pub const THREE_PAY: [u32; 6] = [10, 20, 30, 40, 60, 100];
/// What one, two and three W (cherries) anywhere on the line win, times the bet [fnv_decomp:
/// SlotMachineMenu::InterpretSpin 0x007c5760, DoIdle 0x007c2c70].
pub const W_PAY: [u32; 3] = [2, 5, 10];
/// The symbols' names, by what their pictures show (slots.md §2) [observed: the CSNO ICON
/// order and the textures].
pub const NAMES: [&str; SYMBOLS] = ["Bell", "BAR", "Seven", "Lemon", "Grapes", "Orange", "Cherry"];
const PLURALS: [&str; SYMBOLS] = ["bells", "BARs", "sevens", "lemons", "grapes", "oranges", "cherries"];

/// A symbol's name in the plural ("oranges").
pub fn plural(symbol: u8) -> &'static str {
    PLURALS.get(symbol as usize).copied().unwrap_or("?")
}

/// The reel as it is drawn, the symbol (0 to 6) or [`BLANK`] at each place: dealt out in turn,
/// each symbol with a blank after it while it has stops left [fnv_decomp:
/// SlotMachineMenu::SetupActiveReels 0x007c16b0]. No counts at all give two of each
/// [documented: the shipped records' 2 2 2 2 2 2 2].
pub fn reel(stops: &[u32; SYMBOLS]) -> Vec<u8> {
    let mut left = *stops;
    if left.iter().all(|&n| n == 0) {
        left = [2; SYMBOLS];
    }
    let mut out = Vec::new();
    while left.iter().any(|&n| n > 0) {
        for (s, n) in left.iter_mut().enumerate() {
            if *n > 0 {
                *n -= 1;
                out.extend([s as u8, BLANK]);
            }
        }
    }
    out
}

/// A number from `lo` up to and without `hi` [fnv_decomp: 0x00944460].
fn within(rng: &mut ChaCha8Rng, lo: i32, hi: i32) -> i32 {
    lo + if hi > lo { (rng.next_u32() % (hi - lo) as u32) as i32 } else { 0 }
}

/// What a line of stops is worth, as the menu's luck reads it: 6 three of a kind, 5 two W, 4
/// one W, 1 a pair, 0 nothing [fnv_decomp: SlotMachineMenu::InterpretSpin 0x007c5760].
fn worth(r: &[i32; REELS]) -> i32 {
    const WILD: i32 = 2 * W as i32;
    let pair = |a: usize, b: usize| r[a] == r[b] && r[a] % 2 == 0;
    match r.iter().filter(|&&s| s == WILD).count() {
        _ if pair(0, 1) && r[0] == r[2] => 6,
        2 => 5,
        1 => 4,
        _ if pair(1, 2) || pair(0, 2) || pair(0, 1) => 1,
        _ => 0,
    }
}

/// The player's Luck on a spin: over 5 it makes some near misses good, under 5 it spoils some
/// wins, the likelier the further from 5 [fnv_decomp: SlotMachineMenu::AdjustReels
/// 0x007c58f0]. Whether it bettered the line.
fn luck_turns(rng: &mut ChaCha8Rng, r: &mut [i32; REELS], luck: i32) -> bool {
    const WILD: i32 = 2 * W as i32;
    // A line of nothing is spun again while luck holds; ends for sure as the odds are under 1.
    loop {
        if within(rng, 0, 100) + (luck - 5).abs() * 10 <= 100 {
            return false;
        }
        let kind = worth(r);
        if luck < 5 {
            match kind {
                6 => *r = [if r[0] + 1 > 6 { 0 } else { r[0] + 1 }; REELS],
                4 | 5 => r.iter_mut().filter(|s| **s == WILD).for_each(|s| *s = WILD + 1),
                _ => {}
            }
            return false;
        }
        match kind {
            0 => *r = stops(rng),
            4 => {
                let wild = r.iter().rposition(|&s| s == WILD).unwrap_or(0);
                let odd = r.iter().rposition(|&s| s % 2 != 0);
                let (before, after) = ((wild + 2) % 3, if wild + 1 < 2 { wild + 1 } else { 0 });
                if (r[before] - r[after]).abs() > luck {
                    return false;
                }
                if odd.is_none_or(|o| o == before) {
                    r[before] = r[after];
                } else {
                    r[after] = r[before];
                }
                return true;
            }
            1 | 5 => {
                let (from, to) = if r[0] == r[1] {
                    (0, 2)
                } else if r[0] == r[2] {
                    (0, 1)
                } else {
                    (1, 0)
                };
                let near = (r[from] - r[to]).pow(2) <= luck;
                if near {
                    r[to] = r[from];
                }
                return near;
            }
            _ => return false,
        }
    }
}

/// Where the three reels come to rest, each stop as likely.
fn stops(rng: &mut ChaCha8Rng) -> [i32; REELS] {
    std::array::from_fn(|_| within(rng, 0, STOPS as i32))
}

/// A spin with the player's Luck: the stop each reel comes to rest on, and whether luck
/// bettered it ("You feel lucky").
pub fn spin(rng: &mut ChaCha8Rng, luck: i32) -> ([usize; REELS], bool) {
    let mut r = stops(rng);
    let lucky = luck != 5 && luck_turns(rng, &mut r, luck.clamp(0, 10));
    (r.map(|s| s as usize), lucky)
}

/// The stop on `reel` that shows `symbol`, the first one (for the test aid).
pub fn stop_of(reel: &[u8], symbol: u8) -> Option<usize> {
    reel.iter().position(|&s| s == symbol)
}

/// What a line wins, times the bet, the bet itself staying the player's: three of a symbol 1
/// to 6 its number, else the W anywhere on it; 0 for nothing, the bet lost [fnv_decomp:
/// SlotMachineMenu::DoIdle 0x007c2c70].
pub fn multiple(line: [u8; REELS]) -> u32 {
    if line[0] == line[1] && line[1] == line[2] && line[0] != W {
        return THREE_PAY.get(line[0] as usize).copied().unwrap_or(0);
    }
    let ws = line.iter().filter(|&&s| s == W).count();
    if ws == 0 {
        0
    } else {
        W_PAY[ws - 1]
    }
}

/// The line's win in words ("Three oranges", "One cherry"), none for a loss.
pub fn win_name(line: [u8; REELS]) -> Option<String> {
    win_words(line).map(str::to_string)
}

/// Three of a kind, each as one whole text, so a language file can have a line for it
/// (#3146: a text put together from "Three" and a plural cannot be translated).
const THREES: [&str; SYMBOLS] = ["Three bells", "Three BARs", "Three sevens", "Three lemons", "Three grapes", "Three oranges", "Three cherries"];

/// [`win_name`] as one of a fixed set of texts, each a key of the language files.
pub fn win_words(line: [u8; REELS]) -> Option<&'static str> {
    if multiple(line) == 0 {
        return None;
    }
    if line[0] == line[1] && line[1] == line[2] {
        return Some(THREES.get(line[0] as usize).copied().unwrap_or("?"));
    }
    let ws = line.iter().filter(|&&s| s == W).count();
    Some(if ws == 1 { "One cherry" } else { "Two cherries" })
}

/// The payout list's rows: the symbols each row shows and its multiple (slots.md §3).
pub fn payout_rows() -> Vec<(Vec<u8>, u32)> {
    let mut rows: Vec<(Vec<u8>, u32)> = (0..6u8).map(|s| (vec![s; 3], THREE_PAY[s as usize])).collect();
    for (n, pay) in W_PAY.iter().enumerate() {
        rows.push((vec![W; n + 1], *pay));
    }
    rows
}

/// The machine's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub min_bet: u32,
    pub max_bet: u32,
}

impl Limits {
    pub fn new(min_bet: u32, max_bet: u32) -> Limits {
        let min_bet = min_bet.max(1);
        Limits { min_bet, max_bet: max_bet.max(min_bet) }
    }

    /// The largest bet with `chips` carried (the minimum when fewer).
    pub fn top(&self, chips: u32) -> u32 {
        self.max_bet.min(chips).max(self.min_bet)
    }

    pub fn clamp(&self, bet: u32, chips: u32) -> u32 {
        bet.clamp(self.min_bet, self.top(chips))
    }

    /// One step up or down ([`crate::casino::bet_step`]).
    pub fn step(&self, bet: u32, up: bool, chips: u32) -> u32 {
        self.clamp(crate::casino::bet_step(bet, up, 500, u32::MAX), chips)
    }
}

/// The help message to show as the menu opens, the first time only (as roulette's).
pub fn first_help(g: &mut Game) -> Option<(String, String)> {
    // The player's tweak: no first-time help [design: docs/design/tweaks.md].
    if g.player.slots_help_shown || g.tweaks.no_tutorials {
        return None;
    }
    let m = g.data.messages.get(&HELP_MESSAGE)?;
    let text = m.text.clone()?;
    g.player.slots_help_shown = true;
    Some((m.title.clone().unwrap_or_default(), text))
}

/// A win's celebration in seconds for a line paying `multiple` times the bet: 0 on a
/// loss, 0.8 s at 2 x growing with the prize to 3 s from about 90 x [design: length scales with the prize, up to 3 seconds, small wins get a short one;
/// the curve].
pub fn celebration(multiple: u32) -> f32 {
    if multiple == 0 {
        return 0.0;
    }
    (0.4 + 0.4 * (multiple as f32).log2()).clamp(0.8, 3.0)
}

/// A request from ShowSlotMachineMenuParams (slots.md §1); the engine opens the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotsRequest {
    pub casino: FormId,
    pub min_bet: u32,
    pub max_bet: u32,
    /// What the player must have won at the casino before, 0: nothing.
    pub min_winnings: u32,
    /// The reference whose script asked (the slot machine activated), if any: the engine
    /// seats the player at it.
    pub machine: Option<FormId>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::SeedableRng;

    #[test]
    fn celebrations_grow_with_the_prize_to_three_seconds() {
        assert_eq!(celebration(0), 0.0);
        assert!((celebration(2) - 0.8).abs() < 1e-5);
        assert_eq!(celebration(160), 3.0);
        let mut last = 0.0;
        for m in [2, 5, 10, 20, 40, 80] {
            let s = celebration(m);
            assert!(s > last && s <= 3.0, "{m}: {s}");
            last = s;
        }
    }

    #[test]
    fn the_record_stops_make_the_reel() {
        let r = reel(&[2; 7]);
        assert_eq!(r.len(), 28);
        assert_eq!(r[..STOPS], [0, BLANK, 1, BLANK, 2, BLANK, 3, BLANK, 4, BLANK, 5, BLANK, 6]);
        let skew = reel(&[4, 1, 1, 1, 1, 3, 3]);
        assert_eq!(skew.len(), 28);
        assert_eq!(skew.iter().filter(|&&s| s == 0).count(), 4);
        assert_eq!(skew.iter().filter(|&&s| s == W).count(), 3);
        assert_eq!(reel(&[0; 7]).len(), 28);
        assert_eq!(stop_of(&r, 5), Some(10));
    }

    #[test]
    fn the_payout_screen_pays() {
        assert_eq!(multiple([0, 0, 0]), 10);
        assert_eq!(multiple([1, 1, 1]), 20);
        assert_eq!(multiple([2, 2, 2]), 30);
        assert_eq!(multiple([3, 3, 3]), 40);
        assert_eq!(multiple([4, 4, 4]), 60);
        assert_eq!(multiple([5, 5, 5]), 100);
        assert_eq!(multiple([W, 0, 0]), 2);
        assert_eq!(multiple([W, W, 3]), 5);
        assert_eq!(multiple([W, W, W]), 10);
        // Cherries count wherever they stand; blanks never.
        assert_eq!(multiple([0, W, W]), 5);
        assert_eq!(multiple([W, 0, W]), 5);
        assert_eq!(multiple([0, 0, W]), 2);
        assert_eq!(multiple([0, 0, 1]), 0);
        assert_eq!(multiple([BLANK; 3]), 0);
        assert_eq!(win_name([5, 5, 5]).as_deref(), Some("Three oranges"));
        assert_eq!(win_name([W, 2, 2]).as_deref(), Some("One cherry"));
        assert_eq!(win_name([W, W, W]).as_deref(), Some("Three cherries"));
        assert_eq!(win_name([1, 2, 3]), None);
        // Each three of a kind is the plural's own text (#3146).
        for s in 0..SYMBOLS as u8 {
            assert_eq!(win_words([s; 3]).map(str::to_string), Some(format!("Three {}", plural(s))));
        }
        assert_eq!(payout_rows().len(), 9);
    }

    #[test]
    fn bets_step_within_the_limits_and_the_chips() {
        let l = Limits::new(1, 75);
        assert_eq!(l.step(1, true, 500), 2);
        assert_eq!(l.step(50, true, 500), 60);
        assert_eq!(l.step(75, true, 500), 75);
        assert_eq!(l.step(10, false, 500), 9);
        assert_eq!(l.step(35, true, 30), 30);
        assert_eq!(l.top(500), 75);
        assert_eq!(l.top(20), 20);
        assert_eq!(l.top(0), 1);
        assert_eq!(Limits::new(0, 0), Limits { min_bet: 1, max_bet: 1 });
    }

    #[test]
    fn spins_reach_every_stop() {
        let mut rng = ChaCha8Rng::seed_from_u64(5);
        let mut seen = [0u32; STOPS];
        for _ in 0..1300 {
            for s in spin(&mut rng, 5).0 {
                seen[s] += 1;
            }
        }
        assert!(seen.iter().all(|&n| n > 200));
    }

    /// The house wins at Luck 5 (a sum over every line gives 0.81 back), more at Luck 1, and
    /// a lucky player gets ahead.
    #[test]
    fn luck_turns_the_machine() {
        let reel = reel(&[2; 7]);
        let back = |luck: i32| {
            let mut rng = ChaCha8Rng::seed_from_u64(9);
            let mut chips = 0i64;
            for _ in 0..200_000 {
                let line = spin(&mut rng, luck).0.map(|k| reel[k]);
                let m = multiple(line) as i64;
                chips += if m > 0 { m } else { -1 };
            }
            chips as f64 / 200_000.0
        };
        let exact: f64 = (0..STOPS * STOPS * STOPS)
            .map(|k| multiple([k % STOPS, k / STOPS % STOPS, k / STOPS / STOPS].map(|s| reel[s])) as f64)
            .map(|m| if m > 0.0 { m } else { -1.0 })
            .sum::<f64>()
            / (STOPS * STOPS * STOPS) as f64;
        let (poor, fair, lucky) = (back(1), back(5), back(10));
        assert!(exact < 0.0 && (fair - exact).abs() < 0.03, "{fair} {exact}");
        assert!(poor < fair - 0.05 && lucky > fair + 0.05, "{poor} {fair} {lucky}");
    }
}
