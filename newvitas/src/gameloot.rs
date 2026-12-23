//! The container menu: a container or a body opened shows what it holds beside what the
//! player carries, and items move one way or the other in NVForever's inventories, as the
//! game's own container menu (its two lists, take, put, take all) [documented: the
//! original's ContainerMenu; NVForever engine/nvf-play/src/menu.rs]. Quest items and
//! keys stay with the player. Drawn as the original lays it out
//! (`nvv_game::menus`): the player's half at the left, the container's at the right.

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use std::cell::Cell;
use crate::gamebarter::{is_worn, lot_of, pick, value_rule, worth, Lot};

const CAPS: FormId = FormId(0x0000_000F);

/// A container (or a body) open: its reference and name, which list is picked (0 the
/// container's, 1 the player's), the row picked, each list's category (0 all) and scroll,
/// the last message, what moved.
pub struct LootSession {
    pub container: u32,
    pub name: String,
    pub side: usize,
    pub sel: usize,
    pub cat: [usize; 2],
    pub scroll: [Cell<f32>; 2],
    pub msg: String,
    pub moved: Vec<(String, i32)>,
    /// Pickpocketing: the container is an actor's pockets, every take or placement a try.
    pub steal: bool,
    /// The "How many?" prompt over the picked row: how many of how many.
    pub quantity: Option<(Row, i32, i32)>,
}

impl LootSession {
    pub fn new(container: u32, name: &str) -> LootSession {
        LootSession { container, name: name.to_string(), side: 0, sel: 0, cat: [0; 2], scroll: Default::default(), msg: String::new(), moved: Vec::new(), steal: false, quantity: None }
    }
}

/// One row: an item, its name, how many, its Pip-Boy page (0 weapons .. 4 ammunition),
/// the weight and value of one.
#[derive(Clone)]
pub struct Row {
    pub id: u32,
    /// Which of them: the condition and mods of these units.
    pub lot: Lot,
    pub name: String,
    pub count: i32,
    pub tab: usize,
    pub weight: f32,
    pub value: i32,
    /// One of them is worn or held.
    pub worn: bool,
    /// Weighs nothing now (caps; ammunition outside Hardcore).
    pub free: bool,
}

impl Row {
    /// How many one press moves out of the container (`taking`) or into it; none: the
    /// player is asked (ContainerMenu::HandleSelection @fnv 0x0075be80,
    /// interface/menus/containermenu.cpp: a stack over iInventoryAskQuantityAt asks, what
    /// weighs nothing is taken whole, not from pockets; else one).
    pub fn at_once(&self, taking: bool, pockets: bool) -> Option<i32> {
        if taking && !pockets && self.free {
            Some(self.count)
        } else if self.count > crate::gamebarter::ASK_OVER {
            None
        } else {
            Some(1)
        }
    }
}

/// Both lists, and the player's carried weight and the most they can carry.
pub struct LootView {
    pub container: Vec<Row>,
    pub player: Vec<Row>,
    pub carried: (f32, f32),
}

impl LootView {
    /// A side's rows (0 the container's, 1 the player's) under category `cat`.
    pub fn rows(&self, side: usize, cat: usize) -> Vec<&Row> {
        let all = if side == 0 { &self.container } else { &self.player };
        all.iter().filter(|r| nvv_game::menus::in_category(cat, r.tab)).collect()
    }
}

/// What the item card shows of one item: its page, damage (weapons, all of a shot's
/// projectiles) or damage threshold (armour), the strength it asks, the weight and value
/// of one, the condition of the one its owner would use, the ammunition it takes (its
/// name and how many the owner has).
#[derive(Clone, Debug, Default)]
pub struct ItemFacts {
    pub tab: usize,
    pub damage: Option<f32>,
    /// Damage a second (weapons).
    pub dps: Option<f32>,
    pub threshold: Option<f32>,
    pub resistance: Option<f32>,
    /// The class of a piece of armour ("Light"), and what the item does ("HP +40").
    pub class: Option<String>,
    pub effects: String,
    pub strength: Option<u32>,
    pub weight: f32,
    pub value: i32,
    pub condition: Option<f32>,
    /// Its name, how many are in the magazine and how many besides.
    pub ammo: Option<(String, i32, i32)>,
}

impl ItemFacts {
    /// The card the container and barter menus draw [NVForever barter-menu.md §2, §5:
    /// DAM or DT at the left, WG at the second third, VAL at the third, STR over VAL, the
    /// condition's bar and the ammunition in the second row].
    pub fn card(&self, icon: Option<usize>) -> nvv_game::menus::Card {
        use nvv_game::menus::{Card, Tile};
        let mut tiles = Vec::new();
        if let Some(d) = self.damage {
            tiles.push(Tile { col: 0, row: 0, title: "DAM".into(), value: format!("{}", d.round() as i32) });
        } else if let Some(t) = self.threshold {
            tiles.push(Tile { col: 0, row: 0, title: "DT".into(), value: figure(t) });
        }
        // DPS over the damage, DR over the threshold (item_stats_display.xml).
        if let Some(d) = self.dps {
            tiles.push(Tile { col: 0, row: -1, title: "DPS".into(), value: format!("{}", d.round() as i32) });
        } else if let Some(r) = self.resistance {
            tiles.push(Tile { col: 0, row: -1, title: "DR".into(), value: figure(r) });
        }
        tiles.push(Tile { col: 1, row: 0, title: "WG".into(), value: if self.weight > 0.0 { figure(self.weight) } else { "--".into() } });
        tiles.push(Tile { col: 2, row: 0, title: "VAL".into(), value: if self.value > 0 { self.value.to_string() } else { "--".into() } });
        if let Some(s) = self.strength.filter(|s| *s > 0) {
            tiles.push(Tile { col: 2, row: -1, title: "STR".into(), value: s.to_string() });
        }
        let wide = self.ammo.as_ref().map(|(n, k, rest)| format!("{n} ({k}/{rest})")).or_else(|| self.class.clone());
        Card { icon, tiles, condition: self.condition, wide, effects: self.effects.clone() }
    }
}

/// A figure as the game writes it: whole, else up to two decimals without trailing zeros.
pub fn figure(w: f32) -> String {
    let s = format!("{w:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

impl GameLayer {
    /// What the container holds and what the player can put in it (what is worn with its
    /// mark; not quest items, not keys: ContainerMenu::FilterModeFunc @fnv 0x0075e650,
    /// interface/menus/containermenu.cpp), each by name (caps first), and the player's carried weight.
    pub fn loot_view(&mut self, container: u32, steal: bool) -> LootView {
        let GameLayer::Running(g, ..) = self else { return LootView { container: Vec::new(), player: Vec::new(), carried: (0.0, 0.0) } };
        let forms = g.world.forms;
        let rule = value_rule(g);
        let hardcore = g.hardcore();
        let list = |g: &mut fnv_game::Game<'static>, from: FormId, keep_worn: bool| -> Vec<Row> {
            let mine = from == FormId::PLAYER_REF;
            let locked = if mine { crate::gamebarter::locked_on(g) } else { Vec::new() };
            let Ok(inv) = g.world.inventory_mut(from) else { return Vec::new() };
            let worn = inv.equipped();
            let mut rows: Vec<Row> = Vec::new();
            for (id, extra, n) in inv.groups() {
                let on = is_worn(&worn, forms, id, &extra);
                if n <= 0 || extra.live || (on && (keep_worn || locked.contains(&id))) || ((mine || keep_worn) && forms.is_quest_item(id)) {
                    continue;
                }
                let Some(item) = forms.item(id).filter(|i| !i.non_playable) else { continue };
                if mine && item.kind == fnv_sim::forms::ItemKind::Key {
                    continue;
                }
                let lot = lot_of(&extra);
                if let Some(r) = rows.iter_mut().find(|r| r.id == id.0 && r.lot == lot) {
                    r.count += n;
                    r.worn |= on;
                    continue;
                }
                let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
                let tab = crate::gameitems::tab_of_item(item).unwrap_or(3);
                let weight = item.weight.unwrap_or(0.0);
                let free = id == CAPS || weight <= 0.0 || (item.kind == fnv_sim::forms::ItemKind::Ammo && !hardcore);
                rows.push(Row { free, worn: on, id: id.0, lot, name: crate::gameitems::marked(name, lot.mods), count: n, tab, weight, value: worth(forms, id, lot, rule).round() as i32 });
            }
            // By name in byte order, as the original sorts [observed: NVForever
            // barter-menu.md §3], caps first.
            rows.sort_by(|a, b| (a.id != CAPS.0).cmp(&(b.id != CAPS.0)).then_with(|| a.name.cmp(&b.name)).then_with(|| b.lot.condition.total_cmp(&a.lot.condition)));
            rows
        };
        // Pockets: what is worn or held stays on the victim [NVForever pickpocket.rs: the
        // equipped items listed only with SetPlayerCanPickpocketEquippedItems].
        let worn_too = steal && g.pickpocket_worn(FormId(container));
        let mut container_rows = list(g, FormId(container), steal && !worn_too);
        // The weapon that fell from its hand as it died, lying beside it, is one of the
        // body's things [NVForever nvf-play menu/model.rs `add_dropped_beside`].
        for r in g.world.dropped_beside(FormId(container)) {
            let Some(s) = g.world.peek(r) else { continue };
            let (id, lot, count) = (s.base, lot_of(&s.extra), s.count.max(1));
            let Some(item) = forms.item(id).filter(|i| !i.non_playable) else { continue };
            if let Some(r) = container_rows.iter_mut().find(|r| r.id == id.0 && r.lot == lot) {
                r.count += count;
                continue;
            }
            let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
            container_rows.push(Row { free: false, worn: false, id: id.0, lot, name: crate::gameitems::marked(name, lot.mods), count, tab: crate::gameitems::tab_of_item(item).unwrap_or(3), weight: item.weight.unwrap_or(0.0), value: worth(forms, id, lot, rule).round() as i32 });
        }
        let player_rows = list(g, FormId::PLAYER_REF, false);
        let carried = Self::carried_of(g);
        LootView { container: container_rows, player: player_rows, carried }
    }

    /// The player's carried weight and the most they can carry.
    pub fn carried(&mut self) -> (f32, f32) {
        let GameLayer::Running(g, ..) = self else { return (0.0, 0.0) };
        Self::carried_of(g)
    }

    /// The damage threshold of what the player wears, each piece at its condition, and
    /// their own (the Pip-Boy's ITEMS heading) [NVForever pipboy.md §5].
    pub fn player_dt(&mut self) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 0.0 };
        let Some(d) = crate::gamecombat::data() else { return 0.0 };
        crate::gamecombat::target_armor(g, &d.forms, FormId::PLAYER_REF).0
    }

    /// The player's carried weight and the most they can carry (Carry Weight).
    fn carried_of(g: &mut fnv_game::Game<'static>) -> (f32, f32) {
        Self::carried_by(g, FormId::PLAYER_REF)
    }

    fn carried_by(g: &mut fnv_game::Game<'static>, who: FormId) -> (f32, f32) {
        let hardcore = g.hardcore();
        let forms = g.world.forms;
        let weight = g.world.inventory_mut(who).map(|inv| inv.totals(forms, hardcore).weight as f32).unwrap_or(0.0);
        let most = g.actor_value_now(who, fnv_game::actor_values::CARRY_WEIGHT) as f32;
        (weight, most)
    }

    /// The item card's facts of `item` as `owner` holds it: the one its owner would use.
    pub fn item_facts(&mut self, owner: u32, item: u32) -> Option<ItemFacts> {
        self.item_facts_at(owner, item, None)
    }

    /// [`GameLayer::item_facts`] of the units `lot` names (a menu row's).
    pub fn item_facts_at(&mut self, owner: u32, item: u32, lot: Option<Lot>) -> Option<ItemFacts> {
        let GameLayer::Running(g, ..) = self else { return None };
        let forms = g.world.forms;
        let it = forms.item(FormId(item))?;
        let mut f = ItemFacts { tab: crate::gameitems::tab_of(it.kind).unwrap_or(3), weight: it.weight.unwrap_or(0.0), value: it.value.unwrap_or(0), ..ItemFacts::default() };
        let rules = crate::gamecombat::data();
        let rule = value_rule(g);
        let inv = g.world.inventory_mut(FormId(owner)).ok();
        let condition = inv.as_ref().and_then(|i| i.condition_in_use(FormId(item)));
        let condition = lot.map(|l| l.condition).or(condition);
        f.value = worth(forms, FormId(item), lot.unwrap_or(Lot { condition: condition.unwrap_or(1.0), mods: 0 }), rule).round() as i32;
        match it.kind {
            fnv_sim::forms::ItemKind::Weapon => {
                f.condition = Some(condition.unwrap_or(1.0));
                if let Some(w) = rules.and_then(|d| d.forms.weapons.get(&FormId(item))) {
                    // At its condition (Interface::PopulateItemStatsDisplay @fnv 0x00707e30).
                    let shot = w.base_damage as f32 * fnv_combat::damage::condition_mult(condition.unwrap_or(1.0));
                    f.damage = Some(shot);
                    f.dps = Some(shot * if w.automatic && w.fire_rate > 0.0 { w.fire_rate } else if w.attack_shots_per_sec > 0.0 { w.attack_shots_per_sec } else { 1.0 });
                    f.strength = Some(w.strength_req);
                    let ammo = w.ammo.and_then(|a| match rules.and_then(|d| d.forms.form_lists.get(&a)) {
                        Some(list) => list.first().copied(),
                        None => Some(a),
                    });
                    if let Some(a) = ammo {
                        let name = forms.get(a).and_then(|f| f.name.clone()).unwrap_or_default();
                        let have = g.world.inventory_mut(FormId::PLAYER_REF).map(|i| i.count(a)).unwrap_or(0);
                        if !name.is_empty() {
                            let loaded = have.min(w.clip_size as i32);
                            f.ammo = Some((name, loaded, have - loaded));
                        }
                    }
                }
            }
            fnv_sim::forms::ItemKind::Armor => {
                f.condition = it.health.map(|_| condition.unwrap_or(1.0));
                let stats = rules.and_then(|d| d.forms.armor.get(&FormId(item)));
                let worn = fnv_combat::condition::armor_mult(condition.unwrap_or(1.0));
                f.threshold = stats.map(|a| (a.dt * worn).round()).filter(|t| *t > 0.0);
                f.resistance = stats.map(|a| (a.dr_raw as f32 / 100.0 * worn).round()).filter(|t| *t > 0.0);
                let (key, word) = match it.armor_class {
                    fnv_sim::forms::ArmorClass::Light => ("sArmorWeightLight", "Light"),
                    fnv_sim::forms::ArmorClass::Medium => ("sArmorWeightMedium", "Medium"),
                    fnv_sim::forms::ArmorClass::Heavy => ("sArmorWeightHeavy", "Heavy"),
                };
                f.class = Some(crate::gamewords::word(g, key, word));
            }
            _ => {}
        }
        if !matches!(it.kind, fnv_sim::forms::ItemKind::Weapon) {
            let from = g.data.armor_enchantments.get(&FormId(item)).copied().unwrap_or(FormId(item));
            f.effects = if from == FormId(item) { g.item_effect_text(FormId::PLAYER_REF, from) } else { fnv_game::item_text::changes_text(&g.magic_changes(from)) };
        }
        Some(f)
    }

    /// The container menu of `container` closes after something moved: a living actor (a
    /// companion) reviews what it wears and holds [NVForever menu.rs `close_menu`:
    /// `review_after_trade`]. Whether it was one.
    pub fn loot_reviewed(&mut self, container: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let c = FormId(container);
        if !g.world.placed.get(c).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE")) || g.is_dead(c) {
            return false;
        }
        fnv_game::functions::review_after_trade(g, c);
        true
    }

    /// Why a companion takes no `n` more of an item of `weight`: what it carries and they
    /// would reach what it can (ContainerMenu::ItemSelectCallback @fnv 0x0075dc80,
    /// fallout/interface/menus/containermenu.cpp, the teammate's container alone). It says so.
    pub fn companion_full(&mut self, to: u32, weight: f32, n: i32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = FormId(to);
        if to == FormId::PLAYER_REF.0 || !g.is_teammate(c) || g.is_dead(c) {
            return None;
        }
        let (carried, most) = Self::carried_by(g, c);
        if carried + weight * (n as f32) < most {
            return None;
        }
        let name = g.world.peek(c).and_then(|s| g.world.forms.get(s.base)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(c));
        g.combat_line(c, Some(FormId::PLAYER_REF), "FollowersOverburdened");
        Some(format!("{name} {}", crate::gamewords::word(g, "sTeammateOverencumbered", "can't carry any more.")))
    }

    /// Moves `n` of `item` from `from` to `to`; how many moved.
    pub fn loot_move(&mut self, from: u32, to: u32, (item, lot): (u32, Lot), n: i32) -> i32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        let mut moved = crate::gamecrime::loot_move_at(g, FormId(from), FormId(to), FormId(item), n, pick(lot));
        // Not on the body: its weapon lying beside it.
        if to == FormId::PLAYER_REF.0 {
            for r in g.world.dropped_beside(FormId(from)) {
                let Some(count) = g.world.peek(r).filter(|s| moved < n && s.base.0 == item && lot_of(&s.extra) == lot).map(|s| s.count.max(1)) else { continue };
                if crate::gamecrime::activate(g, r).is_ok_and(|o| o["result"] == "picked_up") {
                    moved += count;
                }
            }
        }
        moved
    }
}

/// Draws the menu: the player's half at the left (its weight carried in the heading),
/// the container's at the right, the picked item's picture and card, the arrow showing
/// where it would go, the buttons, the last message under the menu.
pub fn draw(ui: &mut nvv_render::ui::Ui, art: &nvv_game::hud::HudArt, s: &LootSession, v: &LootView, card: Option<&nvv_game::menus::Card>, chances: &std::collections::HashMap<(usize, u32), i32>) {
    with_menu(ui, s, v, card, chances, |ui, m| nvv_game::menus::draw_item_menu(ui, art, m));
    if let Some((_, amount, most)) = &s.quantity {
        draw_how_many(ui, art, *amount, *most);
    }
}

/// The "How many?" prompt in the game's words.
pub fn draw_how_many(ui: &mut nvv_render::ui::Ui, art: &nvv_game::hud::HudArt, amount: i32, most: i32) {
    let word = |ui: &nvv_render::ui::Ui, key: &str, default: &str| -> String {
        let w = ui.string(key).trim().to_string();
        if w.is_empty() || w == key { default.to_string() } else { w }
    };
    let (how, ok, cancel) = (word(ui, "sHowMany", "How many?"), word(ui, "sOk", "OK"), word(ui, "sCancel", "Cancel"));
    nvv_game::menus::draw_quantity(ui, art, &how, &ok, &cancel, amount, most);
}

/// Hit-tests a front touch `(px, py)` against [`draw`]'s layout.
pub fn touch(ui: &mut nvv_render::ui::Ui, s: &LootSession, v: &LootView, px: f32, py: f32) -> Option<nvv_game::menus::ItemTouch> {
    let empty = std::collections::HashMap::new();
    with_menu(ui, s, v, None, &empty, |ui, m| nvv_game::menus::item_menu_touch(ui, m, px, py))
}

fn with_menu<R>(
    ui: &mut nvv_render::ui::Ui,
    s: &LootSession,
    v: &LootView,
    card: Option<&nvv_game::menus::Card>,
    chances: &std::collections::HashMap<(usize, u32), i32>,
    f: impl FnOnce(&mut nvv_render::ui::Ui, &nvv_game::menus::ItemMenu) -> R,
) -> R {
    use nvv_game::menus::{Flow, Half, ItemMenu, Pad, Row as MRow, CATEGORIES};
    let rows = |side: usize| -> Vec<MRow> {
        v.rows(side, s.cat[side])
            .into_iter()
            .map(|r| {
                let name = match chances.get(&(side, r.id)) {
                    Some(c) if s.steal => format!("{} {c}%", r.name),
                    _ => r.name.clone(),
                };
                MRow { name, count: r.count, equipped: r.worn, ..MRow::default() }
            })
            .collect()
    };
    let (player, container) = (rows(1), rows(0));
    let word = |key: &str, default: &str| -> String {
        let w = ui.string(key).trim().to_string();
        if w.is_empty() || w == key { default.to_string() } else { w }
    };
    let items = word("sInventoryItems", "Items").to_uppercase();
    let title = |side: usize, all: &str| -> String { if s.cat[side] == 0 { all.to_string() } else { CATEGORIES[s.cat[side]].to_uppercase() } };
    let left_title = title(1, &items);
    let right_title = title(0, &s.name);
    let weight = format!("{}   {}/{}", word("sInventoryWeight", "Wg"), v.carried.0.floor() as i32, v.carried.1.round() as i32);
    let picked = if s.side == 0 { container.get(s.sel) } else { player.get(s.sel) };
    let take_all = word("sTakeAll", "Take All");
    let exit = word("sExit", "Exit");
    let m = ItemMenu {
        barter: false,
        left: Half { title: &left_title, figure: &weight, rows: &player, sel: (s.side == 1).then_some(s.sel), scroll: &s.scroll[1] },
        right: Half { title: &right_title, figure: "", rows: &container, sel: (s.side == 0).then_some(s.sel), scroll: &s.scroll[0] },
        focus: if s.side == 1 { 0 } else { 1 },
        card: picked.and(card),
        flow: if picked.is_some() { Flow::Item { to_player: s.side == 0 } } else { Flow::None },
        buttons: [(&take_all, Pad::Square, !v.container.is_empty() && !s.steal), (&exit, Pad::Circle, true)],
        subtitle: &s.msg,
    };
    f(ui, &m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_moves_one_asks_or_takes_what_weighs_nothing_whole() {
        let row = |count: i32, free: bool| Row { worn: false, id: 1, lot: Lot::default(), name: String::new(), count, tab: 4, weight: 0.0, value: 1, free };
        assert_eq!(row(5, false).at_once(true, false), Some(1));
        assert_eq!(row(6, false).at_once(true, false), None);
        assert_eq!(row(200, true).at_once(true, false), Some(200), "ammunition taken");
        assert_eq!(row(200, true).at_once(false, false), None, "and put back: asked");
        assert_eq!(row(200, true).at_once(true, true), None, "out of a pocket: asked");
    }
}
