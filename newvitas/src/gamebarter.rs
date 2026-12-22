//! Phase 9: trading. A merchant's dialogue calls ShowBarterMenu: NVForever records the
//! request (`Game::barter_requests`) and opens its barter menu; New Vitas draws it. The
//! merchant's wares are its merchant container's (ACHR `XMRC`, cooked by `nvv-actors --loot`
//! into `actors/vendors.txt`), the prices NVForever's formula on the game's settings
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
        BarterSession { merchant, name, container, discount, side: 0, sel: 0, cat: [0; 2], scroll: Default::default(), offers: Vec::new(), quantity: None, msg: String::new() }
    }

    /// Offers `n` more of `id` (from the player's inventory, or the merchant's), or takes
    /// `n` back when `n` is negative.
    pub fn offer(&mut self, id: (u32, Lot), from_player: bool, n: i32) {
        nvv_game::barter::offer(&mut self.offers, id, from_player, n);
    }
}

/// The units `lot` names, in an inventory.
pub fn pick(lot: Lot) -> fnv_sim::inventory::Pick {
    fnv_sim::inventory::Pick::row(Some(lot.condition), lot.mods)
}

pub fn lot_of(e: &fnv_sim::inventory::Extra) -> Lot {
    Lot { condition: e.condition_or_whole(), mods: e.mods }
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

    /// NVForever's barter menu is open (a request was made for it).
    pub fn barter_menu_open(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.menu == Some(fnv_game::game::menus::BARTER))
    }

    /// The display name of a reference's base.
    pub fn ref_name(&self, r: u32) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        g.world.peek(FormId(r)).and_then(|s| g.world.forms.get(s.base)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(FormId(r)))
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
        let list = |g: &mut fnv_game::Game<'static>, from: FormId, mult: f64| -> (Vec<Ware>, i32) {
            let mine = from == FormId::PLAYER_REF;
            let locked = if mine { locked_on(g) } else { Vec::new() };
            let Ok(inv) = g.world.inventory_mut(from) else { return (Vec::new(), 0) };
            let worn = if mine { inv.equipped() } else { Vec::new() };
            let mut rows: Vec<Ware> = Vec::new();
            let mut caps = 0;
            for (id, extra, n) in inv.groups() {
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
        let (merchant, merchant_caps) = list(g, FormId(s.container), buy);
        let (player, player_caps) = list(g, FormId::PLAYER_REF, sell);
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
            let (from, to) = if o.from_player { (me, container) } else { (container, me) };
            // The very units offered: their condition, mods and owner go with them.
            let k = crate::gamecrime::hand_over(g, from, to, FormId(o.id), o.count, pick(o.lot));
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
            let k = g.world.remove_item(container, CAPS, (-balance).min(v.merchant_caps)).unwrap_or(0);
            if k > 0 {
                let _ = g.world.add_item(me, CAPS, k);
            }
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
