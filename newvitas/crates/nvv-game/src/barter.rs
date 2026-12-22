//! The barter menu's trade, as the original's [NVForever barter-menu.md §3, §4, §9]:
//! choosing a row offers it (it leaves its owner's list and stands first in the other's,
//! with an open square), choosing an offered row takes it back, and the caps the trade
//! moves are the sum of each line's price times its count. New Vitas's `gamebarter` fills
//! the wares from NVForever's inventories and makes the trade.

/// Stacks larger than this ask how many [NVForever barter-menu.md §7].
pub const ASK_OVER: i32 = 5;

/// Which units of an item a row stands for: those of one condition (0 to 1, a whole one 1)
/// with one set of weapon mods. The menus list each apart, as the original does an item's
/// extra data lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lot {
    pub condition: f32,
    pub mods: u8,
}

impl Default for Lot {
    fn default() -> Lot {
        Lot { condition: 1.0, mods: 0 }
    }
}

/// An item's value at `condition`: value x (base + (1 - base) x mult x (tenths ^ exp)), the
/// settings fItemConditionValueBase, Mult and Exp (ComputeItemValue @fnv 0x00647c00,
/// fallout_shared/gameplayformulas.cpp); its own value when it has no condition (None).
pub fn value_at(value: f32, condition: Option<f32>, (base, mult, exp): (f32, f32, f32)) -> f32 {
    let Some(c) = condition else { return value };
    value * (base + (1.0 - base) * mult * (c.clamp(0.0, 1.0) * 10.0).powf(exp))
}

/// A price in caps: whole ones, halves up; under one cap it keeps a tenth [NVForever
/// barter-menu.md, nvf-play barter.rs `round_price`].
pub fn round_price(p: f32) -> f32 {
    if p <= 0.0 {
        0.0
    } else if p < 1.0 {
        (p * 10.0).round() / 10.0
    } else {
        (p + 0.5).floor()
    }
}

/// Offers `n` more of `id` (from the player's inventory, or the merchant's), or takes
/// `n` back when `n` is negative.
pub fn offer(offers: &mut Vec<Offer>, (id, lot): (u32, Lot), from_player: bool, n: i32) {
    match offers.iter_mut().position(|o| o.id == id && o.lot == lot && o.from_player == from_player) {
        Some(i) => {
            offers[i].count += n;
            if offers[i].count <= 0 {
                offers.remove(i);
            }
        }
        None if n > 0 => offers.push(Offer { id, lot, count: n, from_player }),
        None => {}
    }
}

/// An item offered: its id, how many, whose it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub id: u32,
    pub lot: Lot,
    pub count: i32,
    pub from_player: bool,
}

/// The "How many?" prompt: of `id` (an offer, or an offer taken back), `amount` of `most`.
#[derive(Clone, Debug)]
pub struct Quantity {
    pub id: u32,
    pub lot: Lot,
    pub from_player: bool,
    pub back: bool,
    pub most: i32,
    pub amount: i32,
}

/// An item: its id, name, count, price, Pip-Boy page.
#[derive(Clone)]
pub struct Ware {
    pub id: u32,
    pub lot: Lot,
    pub name: String,
    pub count: i32,
    /// The price of one, rounded ([`round_price`]).
    pub price: f32,
    pub tab: usize,
    /// One of them is worn or held.
    pub worn: bool,
}

/// A row as a half shows it: the ware (its count the shown one) and whether it is an
/// offer from the other half.
#[derive(Clone)]
pub struct TradeRow {
    pub ware: Ware,
    pub offered: bool,
}

/// Both sides' wares and caps.
pub struct BarterView {
    pub merchant: Vec<Ware>,
    pub player: Vec<Ware>,
    pub merchant_caps: i32,
    pub player_caps: i32,
}

impl BarterView {
    pub fn ware(&self, id: u32, lot: Lot, from_player: bool) -> Option<&Ware> {
        (if from_player { &self.player } else { &self.merchant }).iter().find(|w| w.id == id && w.lot == lot)
    }

    /// Half `side`'s rows (0 the merchant's, 1 the player's) under category `cat` with
    /// `offers` made: the other half's offers first, then its own wares less what it offers.
    pub fn shown(&self, offers: &[Offer], side: usize, cat: usize) -> Vec<TradeRow> {
        let mine_from_player = side == 1;
        let mut rows: Vec<TradeRow> = offers
            .iter()
            .filter(|o| o.from_player != mine_from_player)
            .filter_map(|o| self.ware(o.id, o.lot, o.from_player).map(|w| TradeRow { ware: Ware { count: o.count, worn: false, ..w.clone() }, offered: true }))
            .collect();
        let own = if mine_from_player { &self.player } else { &self.merchant };
        for w in own {
            let out: i32 = offers.iter().filter(|o| o.id == w.id && o.lot == w.lot && o.from_player == mine_from_player).map(|o| o.count).sum();
            if w.count - out > 0 {
                rows.push(TradeRow { ware: Ware { count: w.count - out, ..w.clone() }, offered: false });
            }
        }
        rows.retain(|r| crate::menus::in_category(cat, r.ware.tab));
        rows
    }

    /// The caps the trade moves: what the player pays, less than zero when the merchant
    /// pays [NVForever barter-menu.md §4: the sum of each line's price times its count].
    pub fn balance(&self, offers: &[Offer]) -> i32 {
        let sum = |sold: bool| offers.iter().filter(|o| o.from_player == sold).filter_map(|o| self.ware(o.id, o.lot, sold).map(|w| f64::from(w.price) * f64::from(o.count))).sum::<f64>();
        (sum(false) - sum(true)).round() as i32
    }
}

/// A price as the menu writes it: "--" for nothing.
pub fn price_text(p: f32) -> String {
    let p = round_price(p);
    if p <= 0.0 {
        "--".to_string()
    } else if p < 1.0 {
        format!("{p:.1}")
    } else {
        format!("{p:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> BarterView {
        let w = |id, name: &str, count, price| Ware { id, lot: Lot::default(), name: name.into(), count, price, tab: 3, worn: false };
        BarterView { merchant: vec![w(1, "Gold Bar", 1, 9492.0), w(2, "Jet", 4, 18.0)], player: vec![w(3, "Tin Can", 10, 1.0)], merchant_caps: 800, player_caps: 100 }
    }

    #[test]
    fn an_offer_moves_to_the_other_half_first() {
        let v = view();
        let offers = vec![Offer { id: 3, lot: Lot::default(), count: 4, from_player: true }];
        let merchant = v.shown(&offers, 0, 0);
        assert!(merchant[0].offered && merchant[0].ware.id == 3 && merchant[0].ware.count == 4);
        assert_eq!(merchant.len(), 3);
        let player = v.shown(&offers, 1, 0);
        assert_eq!(player.len(), 1);
        assert_eq!(player[0].ware.count, 6);
        assert!(!player[0].offered);
    }

    #[test]
    fn the_balance_is_what_the_player_pays() {
        let v = view();
        let buy = vec![Offer { id: 2, lot: Lot::default(), count: 2, from_player: false }];
        assert_eq!(v.balance(&buy), 36);
        let sell = vec![Offer { id: 3, lot: Lot::default(), count: 10, from_player: true }];
        assert_eq!(v.balance(&sell), -10);
        let both = [buy, sell].concat();
        assert_eq!(v.balance(&both), 26);
    }

    #[test]
    fn taking_an_offer_back_removes_it() {
        let mut offers = Vec::new();
        offer(&mut offers, (3, Lot::default()), true, 2);
        offer(&mut offers, (3, Lot::default()), true, 1);
        assert_eq!(offers, vec![Offer { id: 3, lot: Lot::default(), count: 3, from_player: true }]);
        offer(&mut offers, (3, Lot::default()), true, -3);
        assert!(offers.is_empty());
    }

    #[test]
    fn nothing_is_priced_as_two_dashes() {
        assert_eq!(price_text(0.0), "--");
        assert_eq!(price_text(12.0), "12");
        assert_eq!(price_text(0.45), "0.5");
    }

    #[test]
    fn a_worn_gun_is_worth_less_and_stands_on_its_own_row() {
        let rule = (0.0, 0.0316, 1.5);
        assert!((value_at(750.0, Some(1.0), rule) - 749.46).abs() < 0.05);
        assert!((value_at(750.0, Some(0.5), rule) - 264.97).abs() < 0.05);
        assert_eq!(value_at(18.0, None, rule), 18.0);
        let worn = Lot { condition: 0.5, mods: 0 };
        let mut v = view();
        let w = |lot, price| Ware { id: 9, lot, name: "10mm Pistol".into(), count: 1, price, tab: 0, worn: false };
        v.player = vec![w(Lot::default(), 337.0), w(worn, 119.0)];
        let mut offers = Vec::new();
        offer(&mut offers, (9, worn), true, 1);
        assert_eq!(v.balance(&offers), -119);
        assert_eq!(v.shown(&offers, 1, 0).iter().map(|r| r.ware.lot).collect::<Vec<_>>(), vec![Lot::default()]);
    }
}
