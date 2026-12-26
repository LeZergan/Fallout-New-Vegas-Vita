//! Phase 9: trading. A merchant's dialogue calls ShowBarterMenu: NVForever records the
//! request (`Game::barter_requests`) and opens its barter menu; New Vitas draws it. The
//! merchant's wares are its merchant container's (ACHR `XMRC`, cooked by `nvv-actors --loot`
//! into `actors/vendors.txt`), its own and what it owns around it ([`goods_of`]), the prices NVForever's formula on the game's settings
//! (`fBarterBuyBase` + Barter x `fBarterBuyMult` / 100, at least 1, to buy;
//! `fBarterSellBase` + Barter x `fBarterSellMult` / 100, at most 1, to sell; the request's
//! discount lowers the one and raises the other), and every item and cap moves in
//! NVForever's inventories.
//!
//! As the original's barter menu [NVForever barter-menu.md §3, §4, §9]: choosing a row
//! offers it (it leaves its owner's list and stands first in the other's, with an open
//! square); choosing an offered row takes it back; the caps the trade moves show between
//! the halves; Accept makes the trade (refused when the player is short; a merchant short
//! of caps pays what it has); leaving drops the offers. Stacks of more than five ask how
//! many [NVForever barter-menu.md §7, its owner's threshold].

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use std::cell::Cell;

const CAPS: FormId = FormId(0x0000_000F);

pub use nvv_game::barter::{price_text, BarterView, Lot, Offer, Quantity, Ware, ASK_OVER};

/// A trade under way: the merchant, its container, the discount, which half is picked
/// (0 the merchant's, 1 the player's), the row picked, each half's category and scroll,
/// what is offered, the open quantity prompt, the last message.
pub struct BarterSession {
    pub merchant: u32,
    pub name: String,
    pub container: u32,
    /// Where else its goods are, as they were when the trade began ([`goods_of`]).
    pub also: Goods,
    pub discount: i32,
    pub side: usize,
    pub sel: usize,
    pub cat: [usize; 2],
    pub scroll: [Cell<f32>; 2],
    pub offers: Vec<Offer>,
    pub quantity: Option<Quantity>,
    pub msg: String,
}

impl BarterSession {
    pub fn new(merchant: u32, name: String, container: u32, discount: i32) -> BarterSession {
        BarterSession { merchant, name, container, also: Goods::default(), discount, side: 0, sel: 0, cat: [0; 2], scroll: Default::default(), offers: Vec::new(), quantity: None, msg: String::new() }
    }

    /// The inventories the merchant sells from, its merchant container first.
    fn sources(&self) -> Vec<FormId> {
        std::iter::once(FormId(self.container)).chain(self.also.held.iter().copied()).collect()
    }

    /// Offers `n` more of `id` (from the player's inventory, or the merchant's), or takes
    /// `n` back when `n` is negative.
    pub fn offer(&mut self, id: (u32, Lot), from_player: bool, n: i32) {
        nvv_game::barter::offer(&mut self.offers, id, from_player, n);
    }
}

/// What a merchant sells besides its merchant container's goods: the inventories, and the items
/// that lie about.
#[derive(Clone, Default)]
pub struct Goods {
    pub held: Vec<FormId>,
    pub lying: Vec<FormId>,
}

/// The goods of `merchant` besides `container`'s: its own inventory (what it does not wear), and
/// in its cell every container and every item of its own, or of a faction of its whose vendors
/// may sell what the faction owns (TESDataHandler::CreateBarterContainer @fnv 0x0046f310,
/// tesdatahandler.cpp; TESObjectCELL::FillBarterContainer @fnv 0x0054b260, tesobjectcell.cpp;
/// TESObjectREFR::IsAnOwner @fnv 0x005785e0, tesobjectrefr.cpp). A container has its goods from
/// the start (TESObjectREFR::InitItem).
pub fn goods_of(g: &fnv_game::Game<'static>, merchant: FormId, container: FormId) -> Goods {
    let w = &g.world;
    let mut goods = Goods { held: if merchant == container { Vec::new() } else { vec![merchant] }, lying: Vec::new() };
    let at = |r: FormId| w.peek(r).map(|s| (s.cell, s.base, s.extra.owner)).or_else(|| w.placed.get(r).map(|p| (p.cell, p.base, p.owner)));
    let Some((Some(cell), base, _)) = at(merchant) else { return goods };
    let factions = g.allow_sell_factions(merchant);
    let mut here: Vec<FormId> = w.placed.by_cell.get(&cell).into_iter().flatten().copied().collect();
    w.changed_in_cell(cell, &mut here);
    here.sort();
    here.dedup();
    for r in here {
        let Some((now, item, Some(owner))) = at(r) else { continue };
        let its = now == Some(cell) && r != container && r != merchant && (owner == base || factions.contains(&owner));
        if !its || w.peek(r).is_some_and(|s| s.deleted()) || !w.is_enabled(r).unwrap_or(false) {
            continue;
        }
        if w.forms.sig(item) == Some(*b"CONT") {
            goods.held.push(r);
        } else if w.forms.item(item).is_some() {
            goods.lying.push(r);
        }
    }
    goods
}

/// The units `lot` names, in an inventory.
pub fn pick(lot: Lot) -> fnv_sim::inventory::Pick {
    fnv_sim::inventory::Pick::row(Some(lot.condition), lot.mods)
}

pub fn lot_of(e: &fnv_sim::inventory::Extra) -> Lot {
    Lot { condition: e.condition_or_whole(), mods: e.mods }
}

/// The item that lies at `r`, unless it is gone by now.
fn lying_units(g: &fnv_game::Game<'static>, r: FormId) -> Option<(FormId, fnv_sim::inventory::Extra, i32)> {
    match g.world.peek(r) {
        Some(s) => (!s.deleted()).then(|| (s.base, s.extra, s.count.max(1))),
        // As it will be once something changes it (World::get).
        None => g.world.placed.get(r).map(|p| (p.base, fnv_sim::inventory::Extra { condition: p.health, owner: p.owner, ..Default::default() }, g.world.forms.placed_count(p.base, p.count).max(1))),
    }
}

/// Up to `left` of the units `o` names bought from those that lie about: no one's from then on, as
/// all that is bought, and out of the world [NVForever menu/model.rs `buy_owned_loose`].
fn buy_lying(g: &mut fnv_game::Game<'static>, lying: &[FormId], o: &Offer, left: i32) -> i32 {
    let mut got = 0;
    for &r in lying {
        let Some((id, extra, have)) = lying_units(g, r).filter(|_| got < left) else { continue };
        if id.0 != o.id || lot_of(&extra) != o.lot {
            continue;
        }
        let n = have.min(left - got);
        let unowned = fnv_sim::inventory::Extra { owner: None, ..extra };
        if g.world.add_item_extra(FormId::PLAYER_REF, id, n, unowned).is_err() {
            continue;
        }
        if n < have {
            if let Ok(s) = g.world.get(r) {
                s.count = have - n;
            }
        } else {
            let _ = g.world.set_deleted(r, true);
        }
        got += n;
    }
    got
}

/// How many of the units `o` names `from` can sell: what the merchant itself wears stays on it.
fn spare(g: &mut fnv_game::Game<'static>, merchant: FormId, from: FormId, o: &Offer) -> i32 {
    if from != merchant {
        return o.count;
    }
    let forms = g.world.forms;
    let Ok(inv) = g.world.inventory_mut(from) else { return 0 };
    let on = inv.equipped();
    let n = inv.groups().filter(|(id, e, _)| id.0 == o.id && lot_of(e) == o.lot && !is_worn(&on, forms, *id, e)).map(|(_, _, n)| n).sum();
    n
}

/// Whether these units stay with their wearer: the piece worn or the weapon held, not
/// another of the same kind in the pack; of anything else in use (ammunition) all of it.
pub fn is_worn(worn: &[FormId], forms: &fnv_sim::FormStore, id: FormId, e: &fnv_sim::inventory::Extra) -> bool {
    use fnv_sim::forms::ItemKind;
    let single = forms.item(id).is_some_and(|i| matches!(i.kind, ItemKind::Weapon | ItemKind::Armor));
    if single { e.equipped } else { worn.contains(&id) }
}

/// What the player wears or holds by a script that will not let it off (EquipItem's
/// NoUnequipFlag): it is not in the menus' lists.
pub fn locked_on(g: &fnv_game::Game<'static>) -> Vec<FormId> {
    let me = FormId::PLAYER_REF;
    let worn = g.world.peek(me).and_then(|s| s.inventory.as_ref()).map(|i| i.equipped()).unwrap_or_default();
    worn.into_iter().filter(|&i| g.world.equip_lock(me, i) == Some(fnv_sim::world::EquipLock::NoUnequip)).collect()
}

/// The services of `merchant` (its AI data's flags, its template's when it uses them).
fn services_of(g: &fnv_game::Game<'static>, merchant: FormId) -> u32 {
    let Some(base) = g.world.peek(merchant).map(|s| s.base) else { return 0 };
    g.data.actors.get(&g.data.base_template_source(base, |d| d.template_ai)).map_or(0, |d| d.services)
}

/// Whether one with `services` (none known: all) deals in a kind of thing; an ingestible's
/// `equip_type`: 10 chems, 11 stimpaks, 12 food, 13 alcohol.
fn dealt_in(services: u32, kind: fnv_sim::forms::ItemKind, equip_type: Option<i64>) -> bool {
    use fnv_sim::forms::ItemKind as K;
    let needs = match kind {
        K::Weapon | K::Ammo => 1,
        K::Armor => 2,
        K::Book => 8,
        K::Misc | K::ItemMod | K::Note => 0x400,
        K::Aid => match equip_type {
            Some(10) => 0x20,
            Some(11) => 0x40,
            Some(12) => 0x10,
            Some(13) => 4,
            _ => 0,
        },
        _ => 0,
    };
    services == 0 || needs == 0 || services & needs != 0
}

/// The settings fItemConditionValueBase, Mult and Exp.
pub fn value_rule(g: &fnv_game::Game<'static>) -> (f32, f32, f32) {
    let s = |n: &str, d: f64| g.setting_number(n, d) as f32;
    (s("fItemConditionValueBase", 0.0), s("fItemConditionValueMult", 0.0316), s("fItemConditionValueExp", 1.5))
}

/// What one unit of `id` is worth: its value at its condition, and its mods' own
/// (ExtraDataList value, GetStackRecordValue @fnv 0x004bd400).
pub fn worth(forms: &fnv_sim::FormStore, id: FormId, lot: Lot, rule: (f32, f32, f32)) -> f32 {
    let Some(item) = forms.item(id) else { return 0.0 };
    let condition = item.health.filter(|h| *h > 0).map(|_| lot.condition);
    nvv_game::barter::value_at(item.value.unwrap_or(0) as f32, condition, rule) + forms.mods_value(id, lot.mods) as f32
}

impl GameLayer {
    /// The barter request a script made (ShowBarterMenu), if any: merchant and discount.
    pub fn take_barter(&mut self) -> Option<(u32, i32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        if g.barter_requests.is_empty() {
            return None;
        }
        let r = g.barter_requests.remove(0);
        Some((r.merchant.0, r.discount))
    }

    /// Where `merchant`'s goods are, as NVForever has it now: SetMerchantContainer's
    /// container, else the reference's own (XMRC, from game.snap).
    pub fn merchant_container(&self, merchant: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.merchant_container(FormId(merchant)).map(|c| c.0)
    }

    /// A trade with `merchant` begun.
    pub fn barter_begin(&mut self, merchant: u32, container: u32, discount: i32) -> BarterSession {
        let mut s = BarterSession::new(merchant, self.ref_name(merchant), container, discount);
        if let GameLayer::Running(g, ..) = self {
            s.also = goods_of(g, FormId(merchant), FormId(container));
        }
        s
    }

    /// NVForever's barter menu is open (a request was made for it).
    pub fn barter_menu_open(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.menu == Some(fnv_game::game::menus::BARTER))
    }

    /// The display name of a reference's base.
    pub fn ref_name(&self, r: u32) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        crate::gamewords::shown_name(g, FormId(r)).unwrap_or_default()
    }

    /// The price multipliers (to buy, to sell) for the player now.
    fn barter_mults(g: &mut fnv_game::Game<'static>, discount: i32) -> (f64, f64) {
        let skill = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::BARTER);
        let buy = (g.setting_number("fBarterBuyBase", 1.55) + skill * g.setting_number("fBarterBuyMult", -0.45) / 100.0).max(1.0);
        let sell = (g.setting_number("fBarterSellBase", 0.45) + skill * g.setting_number("fBarterSellMult", 0.45) / 100.0).min(1.0);
        let d = f64::from(discount) / 100.0;
        (buy * (1.0 - d), sell * (1.0 + d))
    }

    /// What both sides offer: the merchant's container (what its services deal in) and the
    /// player's inventory, what is worn with its mark (not quest items, not keys, not caps,
    /// not what a script locked on), each with its price (BarterMenu::PlayerFirstPassFilterFunc
    /// @fnv 0x0072e570, VendorFirstPassFilterFunc @fnv 0x0072e6c0, bartermenu.cpp).
    pub fn barter_view(&mut self, s: &BarterSession) -> BarterView {
        let GameLayer::Running(g, ..) = self else { return BarterView { merchant: Vec::new(), player: Vec::new(), merchant_caps: 0, player_caps: 0 } };
        let (buy, sell) = Self::barter_mults(g, s.discount);
        let forms = g.world.forms;
        let rule = value_rule(g);
        let deals = services_of(g, FormId(s.merchant));
        let list = |g: &mut fnv_game::Game<'static>, from: &[FormId], lying: &[FormId], mult: f64| -> (Vec<Ware>, i32) {
            let mine = from == [FormId::PLAYER_REF];
            let locked = if mine { locked_on(g) } else { Vec::new() };
            let mut worn = Vec::new();
            let mut units: Vec<(FormId, fnv_sim::inventory::Extra, i32)> = Vec::new();
            for &f in from {
                let Ok(inv) = g.world.inventory_mut(f) else { continue };
                let on = if mine || f.0 == s.merchant { inv.equipped() } else { Vec::new() };
                // What the merchant itself wears is not for sale.
                units.extend(inv.groups().filter(|(id, e, _)| mine || !is_worn(&on, forms, *id, e)));
                if mine {
                    worn = on;
                }
            }
            units.extend(lying.iter().filter_map(|&r| lying_units(g, r)));
            let mut rows: Vec<Ware> = Vec::new();
            let mut caps = 0;
            for (id, extra, n) in units {
                if n <= 0 || extra.live {
                    continue;
                }
                if id == CAPS {
                    caps += n;
                    continue;
                }
                let on = is_worn(&worn, forms, id, &extra);
                if (on && locked.contains(&id)) || forms.is_quest_item(id) {
                    continue;
                }
                let Some(item) = forms.item(id).filter(|i| !i.non_playable) else { continue };
                // Keys are not listed on either side [NVForever barter-menu.md §4].
                if item.kind == fnv_sim::forms::ItemKind::Key || (!mine && !dealt_in(deals, item.kind, g.data.ingestibles.get(&id).map(|d| d.equip_type as i64))) {
                    continue;
                }
                let lot = lot_of(&extra);
                if let Some(w) = rows.iter_mut().find(|w| w.id == id.0 && w.lot == lot) {
                    w.count += n;
                    w.worn |= on;
                    continue;
                }
                let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
                let price = nvv_game::barter::round_price(worth(forms, id, lot, rule) * mult as f32);
                let tab = crate::gameitems::tab_of(item.kind).unwrap_or(3);
                rows.push(Ware { id: id.0, lot, name: crate::gameitems::marked(name, lot.mods), count: n, price, tab, worn: on });
            }
            rows.sort_by(|a, b| a.name.cmp(&b.name).then(b.lot.condition.total_cmp(&a.lot.condition)));
            (rows, caps)
        };
        let (merchant, merchant_caps) = list(g, &s.sources(), &s.also.lying, buy);
        let (player, player_caps) = list(g, &[FormId::PLAYER_REF], &[], sell);
        BarterView { merchant, player, merchant_caps, player_caps }
    }

    /// Makes the trade offered: every offered item changes hands, and the balance in caps
    /// (a merchant short of caps pays what it has). Refused when the player has too few
    /// caps. A line for the log.
    pub fn barter_accept(&mut self, s: &BarterSession) -> Result<String, String> {
        let v = self.barter_view(s);
        let balance = v.balance(&s.offers);
        if balance > v.player_caps {
            return Err("You don't have enough caps.".to_string());
        }
        let GameLayer::Running(g, ..) = self else { return Err(String::new()) };
        let (container, me) = (FormId(s.container), FormId::PLAYER_REF);
        let mut moved = Vec::new();
        for o in &s.offers {
            // The very units offered: their condition, mods and owner go with them.
            let k = if o.from_player {
                crate::gamecrime::hand_over(g, me, container, FormId(o.id), o.count, pick(o.lot))
            } else {
                let mut k = 0;
                for from in s.sources() {
                    let n = (o.count - k).min(spare(g, FormId(s.merchant), from, o));
                    if n > 0 {
                        k += crate::gamecrime::hand_over(g, from, me, FormId(o.id), n, pick(o.lot));
                    }
                }
                k + buy_lying(g, &s.also.lying, o, o.count - k)
            };
            if k > 0 {
                if !o.from_player {
                    crate::gamecrime::gained(g, FormId(o.id));
                }
                let name = v.ware(o.id, o.lot, o.from_player).map_or_else(String::new, |w| w.name.clone());
                moved.push(format!("{} {name} x{k}", if o.from_player { "sold" } else { "bought" }));
            }
        }
        let paid = if balance > 0 {
            let k = g.world.remove_item(me, CAPS, balance).unwrap_or(0);
            if k > 0 {
                let _ = g.world.add_item(container, CAPS, k);
            }
            -k
        } else if balance < 0 {
            let owed = (-balance).min(v.merchant_caps);
            let mut k = 0;
            for from in s.sources() {
                if k < owed {
                    k += g.world.remove_item(from, CAPS, owed - k).unwrap_or(0);
                }
            }
            if k > 0 {
                let _ = g.world.add_item(me, CAPS, k);
            }
            // The rest from the caps that lie about.
            let caps = Offer { id: CAPS.0, lot: lot_of(&Default::default()), count: owed - k, from_player: false };
            k += buy_lying(g, &s.also.lying, &caps, owed - k);
            k
        } else {
            0
        };
        // [NVForever menu/model.rs `accept`: `out.traded`.]
        g.count_stat(fnv_game::misc_stats::BARTER_AMOUNT_TRADED, f64::from(paid.unsigned_abs()));
        Ok(format!("{}; the player's caps {paid:+}", moved.join(", ")))
    }

    /// The trade is over: NVForever's barter menu closes.
    pub fn barter_close(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            if g.menu == Some(fnv_game::game::menus::BARTER) {
                g.close_menu();
            }
        }
    }
}

#[cfg(test)]
#[test]
fn a_merchant_deals_in_its_services() {
    use fnv_sim::forms::ItemKind as K;
    assert!(dealt_in(1, K::Ammo, None) && !dealt_in(1, K::Armor, None));
    assert!(dealt_in(0x40, K::Aid, Some(11)) && !dealt_in(0x40, K::Aid, Some(10)));
    assert!(dealt_in(0, K::Weapon, None) && dealt_in(2, K::Light, None));
}

/// Over a cooked game: a merchant sells what it owns where it stands, and what is bought from a
/// shelf is off it and no one's.
#[cfg(test)]
#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn a_merchant_sells_what_it_owns_around_it() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);
    let s: State = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let s: &'static State = Box::leak(Box::new(s));
    let mut g = fnv_game::Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
    g.new_game();
    let mut refs: Vec<FormId> = g.world.placed.by_cell.values().flatten().copied().collect();
    refs.sort();
    let (mut merchants, mut with_boxes, mut bought) = (0, 0, 0);
    for m in refs {
        let Some(c) = g.merchant_container(m) else { continue };
        let goods = goods_of(&g, m, c);
        merchants += 1;
        let cell = g.world.peek(m).map(|r| r.cell).or_else(|| g.world.placed.get(m).map(|p| p.cell)).unwrap();
        for &r in goods.held.iter().filter(|r| **r != m).chain(&goods.lying) {
            assert!(r != c && r != FormId::PLAYER_REF, "{m:?} sells {r:?} twice");
            assert_eq!(g.world.placed.get(r).map(|p| p.cell), Some(cell), "{m:?} sells {r:?} of another place");
        }
        with_boxes += usize::from(goods.held.iter().any(|r| *r != m));
        let Some(&r) = goods.lying.first().filter(|_| bought < 20) else { continue };
        let (id, extra, n) = lying_units(&g, r).unwrap();
        let had = g.world.inventory_mut(FormId::PLAYER_REF).unwrap().count(id);
        let forms_say = g.world.get(r).map(|s| (s.count.max(1), s.extra.condition)).unwrap();
        let o = Offer { id: id.0, lot: lot_of(&extra), count: n, from_player: false };
        assert_eq!(buy_lying(&mut g, &[r], &o, n), n);
        assert_eq!(g.world.inventory_mut(FormId::PLAYER_REF).unwrap().count(id), had + n);
        assert_eq!(buy_lying(&mut g, &[r], &o, n), 0, "{r:?} is sold once");
        assert_eq!((n, extra.condition), (forms_say.0, forms_say.1), "{r:?} is sold as it was placed");
        assert!(!goods_of(&g, m, c).lying.contains(&r));
        bought += 1;
    }
    println!("{merchants} merchants, {with_boxes} with boxes of their own, {bought} items bought off shelves");
    assert!(merchants > 20 && with_boxes > 0 && bought > 0);
}
