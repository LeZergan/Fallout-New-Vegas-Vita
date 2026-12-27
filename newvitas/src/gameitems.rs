//! Phases 5 and 6: the player's things and fights by NVForever's rules.
//!
//! - Inventory: the Pip-Boy's ITEMS pages list NVForever's own inventory of the player
//!   (weapons, apparel, aid, misc with caps, ammo); X equips, takes off or uses an item
//!   (`Game::consume` for aid: its real effects, a Stimpak heals as the game's does).
//! - Searching a body or a container takes what NVForever has in it (its rolled leveled
//!   lists), into the player's inventory.
//! - The player's health is NVForever's (its maximum by its rules, levels raising it); hits
//!   on the player and the player's hits on actors go through `Game::hit`: the actor's
//!   health, its death, the XP for it, the quests that wait on it.
//! - Levels: when NVForever says a level is due, the level-up screen spends its skill points
//!   and, every other level, takes a perk (`crate::gamelevelup`).

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// Caps001.
const CAPS: FormId = FormId(0x0000_000F);

/// An item as the Pip-Boy lists it.
pub struct InvItem {
    pub id: u32,
    pub name: String,
    pub count: i32,
    /// The ITEMS sub-tab: 0 weapons, 1 apparel, 2 aid, 3 misc, 4 ammo.
    pub tab: usize,
    pub equipped: bool,
    pub weight: f32,
    pub value: i32,
    pub lot: crate::gamebarter::Lot,
    pub key: bool,
}

/// What a hit did (`Game::hit`).
pub struct HitView {
    pub health: f32,
    pub max: f32,
    pub died: bool,
    pub xp: f32,
}

/// The player's level as NVForever counts it.
pub struct LevelView {
    pub level: i32,
    /// The level cap.
    pub max: i32,
    pub xp: f64,
    pub this: f64,
    pub next: f64,
    pub due: bool,
}

pub(crate) fn tab_of(kind: fnv_sim::forms::ItemKind) -> Option<usize> {
    use fnv_sim::forms::ItemKind::*;
    Some(match kind {
        Weapon => 0,
        Armor => 1,
        Aid => 2,
        Ammo => 4,
        Book | Key | Misc | Note | CasinoChip | CaravanCard | CaravanMoney | ItemMod | Light => 3,
    })
}

/// [`tab_of`] of an item: a book that teaches a skill is with the aid items [NVForever
/// menu/model.rs `Category::of`, observed in the original].
pub(crate) fn tab_of_item(item: &fnv_sim::forms::Item) -> Option<usize> {
    if item.kind == fnv_sim::forms::ItemKind::Book && item.teaches.is_some() {
        return Some(2);
    }
    tab_of(item.kind)
}

/// A list's name of an item: a weapon with a mod on has a "+" after its own
/// (InventoryListBox::PopulateInventoryList, decomp fallout/interface/listbox.cpp:3257;
/// InventoryMenu::InitFunc @fnv 0x00782850).
pub(crate) fn marked(mut name: String, mods: u8) -> String {
    if mods != 0 {
        name.push('+');
    }
    name
}

impl GameLayer {
    /// The player's inventory, as the Pip-Boy lists it (playable items, by tab and name).
    pub fn inventory(&self) -> Vec<InvItem> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let Some(inv) = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()) else { return Vec::new() };
        let worn = inv.equipped();
        let forms = g.world.forms;
        let rule = crate::gamebarter::value_rule(g);
        let mut out: Vec<InvItem> = Vec::new();
        // Units of a weapon or a piece of apparel with their own condition or mods, and the
        // one worn, are a row each [NVForever menu/model.rs, `rows_of`].
        for (id, extra, n) in inv.groups() {
            if n <= 0 {
                continue;
            }
            let Some(item) = forms.item(id) else { continue };
            let apart = matches!(item.kind, fnv_sim::forms::ItemKind::Weapon | fnv_sim::forms::ItemKind::Armor);
            let lot = if apart { crate::gamebarter::lot_of(&extra) } else { crate::gamebarter::Lot::default() };
            let equipped = if apart { extra.equipped } else { worn.contains(&id) };
            if let Some(row) = out.iter_mut().find(|r| r.id == id.0 && r.lot == lot && r.equipped == equipped) {
                row.count += n;
                continue;
            }
            if item.non_playable {
                continue;
            }
            let Some(tab) = tab_of_item(item) else { continue };
            let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
            let value = crate::gamebarter::worth(forms, id, lot, rule).round() as i32;
            out.push(InvItem { id: id.0, name: marked(name, lot.mods), count: n, tab, equipped, weight: item.weight.unwrap_or(0.0), value, lot, key: item.kind == fnv_sim::forms::ItemKind::Key });
        }
        // By name, then the better condition, then the one worn (InventoryMenu::SortFunc
        // @fnv 0x007824e0, fallout/interface/menus/inventorymenu.cpp).
        out.sort_by(|a, b| a.tab.cmp(&b.tab).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(b.lot.condition.total_cmp(&a.lot.condition)).then(b.equipped.cmp(&a.equipped)));
        out
    }

    /// How many of an item the player has.
    pub fn item_count(&self, id: u32) -> i32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map_or(0, |i| i.count(FormId(id)))
    }

    pub fn caps(&self) -> i32 {
        self.item_count(CAPS.0)
    }

    /// How many rounds the player has of any of `ids` (a weapon's ammunition).
    pub fn ammo_count(&self, ids: &[u32]) -> i32 {
        ids.iter().map(|&a| self.item_count(a)).sum()
    }

    /// `n` rounds of a weapon's ammunition spent (the first kind there is some of).
    pub fn spend_ammo(&mut self, ids: &[u32], n: i32) {
        let Some(&id) = ids.iter().find(|&&a| self.item_count(a) > 0) else { return };
        if let GameLayer::Running(g, ..) = self {
            let _ = g.world.remove_item(FormId::PLAYER_REF, FormId(id), n);
        }
    }

    /// The SOUN aid item `id` plays as it is used (ALCH ENIT `sound_consume`), if any.
    pub fn consume_sound(&self, id: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.data.ingestibles.get(&FormId(id)).and_then(|i| i.consume_sound).map(|s| s.0)
    }

    /// X on an item in the Pip-Boy: aid is used (its effects), a weapon or apparel put on or
    /// taken off. A line for the log; None when nothing happened.
    pub fn use_item(&mut self, id: u32) -> Option<String> {
        self.use_item_on(id, None)
    }

    /// [`GameLayer::use_item`] aimed at one limb (its condition code, 25-30): the Pip-Boy
    /// CND page's Stimpak on the limb chosen gives it the whole of its restore
    /// [NVForever aid.rs, `Game::ingest_on`].
    pub fn use_item_on(&mut self, id: u32, limb: Option<u16>) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let item = FormId(id);
        let forms = g.world.forms;
        let kind = forms.item(item)?.kind;
        let name = forms.get(item).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(item));
        use fnv_sim::forms::ItemKind::*;
        match kind {
            // A poison is not drunk: it goes on the melee or unarmed weapon in hand, the
            // first use asking, the second putting it on [NVForever weapon_poison.rs].
            Aid if g.is_poison(item) => {
                use fnv_game::weapon_poison::PoisonUse;
                if g.world.remove_item(FormId::PLAYER_REF, item, 1).unwrap_or(0) < 1 {
                    return None;
                }
                let used = g.use_poison(item);
                if !matches!(used, PoisonUse::Applied { .. }) {
                    let _ = g.world.add_item(FormId::PLAYER_REF, item, 1);
                }
                Some(match used {
                    PoisonUse::Applied { weapon } => format!("{{%s: poisoned with %s|{}|{name}}}", crate::gamewords::shown_name(g, weapon).unwrap_or_default()),
                    PoisonUse::Asks { weapon } => format!("{} {}? ({name})", crate::gamewords::word(g, "sPoisonConfirmMessage", "Do you want to poison the").trim().trim_end_matches(':'), crate::gamewords::shown_name(g, weapon).unwrap_or_default()),
                    PoisonUse::NoWeapon => match g.world.setting_value("sPoisonNoWeaponMessage") {
                        Some(fnv_sim::settings::Setting::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
                        _ => "Equip a weapon that can be poisoned first.".to_string(),
                    },
                })
            }
            Aid => {
                use fnv_game::{actor_values::HEALTH, aid::ChangeKind};
                g.forget_poison_question();
                let player = FormId::PLAYER_REF;
                let count = g.world.item_count(player, item).unwrap_or(0);
                let hp_before = g.health_of(player).0;
                let effects = match g.consume_on(player, item, limb) {
                    Ok(effects) => effects,
                    Err(e) => {
                        crate::info!("Pip-Boy: {name} not used ({e})");
                        return Some(crate::gamewords::said(g, "sCantEquipGeneric", "You cannot use this item."));
                    }
                };
                if effects.is_empty() && g.world.item_count(player, item).unwrap_or(0) >= count {
                    return Some(crate::gamewords::said(g, "sCantEquipGeneric", "You cannot use this item."));
                }
                let gained = g.health_of(player).0 - hp_before;
                let healing = g.effects.iter().filter_map(|e| {
                    let c = e.change?;
                    (e.source == item && e.target == player && !e.inactive && !e.permanent
                        && c.code == HEALTH && c.kind == ChangeKind::PerSecond && c.amount > 0.0)
                        .then_some((c.amount, (e.duration - e.elapsed).max(0.0)))
                }).fold((0.0f64, 0.0f64), |(rate, time), (r, t)| (rate + r, time.max(t)));
                if healing.0 > 0.0 {
                    Some(format!("{name}: {{healing over time}} ({:.0})", healing.1.ceil()))
                } else if gained > 0.0 {
                    Some(format!("{name}: +{gained:.0} {{HP}}"))
                } else {
                    Some(format!("{{Used}} {name}"))
                }
            }
            // A skill book is read and used up: its skill's permanent value rises by the
            // book's points (Comprehension's more), Books Read counts one [NVForever
            // books.rs, skill-books.md].
            Book => {
                let skill = g.book_skill(item)?;
                if g.book_refused(item) {
                    return Some(format!("{name}: {{you know all it teaches}}"));
                }
                if g.world.remove_item(FormId::PLAYER_REF, item, 1).unwrap_or(0) < 1 {
                    return None;
                }
                let r = g.read_book(FormId::PLAYER_REF, item)?;
                let skill_name = g.data.actor_value_info(skill).map(|i| i.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| g.av_short_name(skill));
                // sSkillIncreasedNum: "%s increased by %d".
                let words = crate::gamewords::word(g, "sSkillIncreasedNum", "%s increased by %d");
                Some(words.replacen("%s", &skill_name, 1).replacen("%d", &format!("{:.0}", r.points), 1))
            }
            Weapon | Armor => {
                let on = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&item));
                let edid = forms.get(item).and_then(|f| f.edid.clone())?;
                // Every one carried broken (`World::equip_at`'s own refusal, in the game's words).
                if !on && kind == Weapon && g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| !i.has_sound_at(item, fnv_sim::inventory::Pick::ANY)) {
                    return Some(crate::gamewords::said(g, "sCantEquipBrokenItem", "Broken items cannot be equipped until they have been repaired."));
                }
                let verb = if on { "UnequipItem" } else { "EquipItem" };
                // The script functions, with their events (OnEquip, the slots, worn enchantments).
                let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
                match g.run_source(&format!("player.{verb} {edid}"), ctx) {
                    Ok(_) => Some(format!("{{{}|{name}}}", if on { "Took off %s" } else { "Equipped %s" })),
                    Err(e) => {
                        crate::info!("Pip-Boy: {name}: {verb} refused ({e})");
                        Some(if on { crate::gamewords::said(g, "sCantUnequipGeneric", "You cannot unequip this item.") } else { crate::gamewords::said(g, "sCantEquipGeneric", "You cannot use this item.") })
                    }
                }
            }
            _ => None,
        }
    }

    /// Puts on (or takes in hand) the units `lot` names of a weapon or a piece of apparel,
    /// in place of others of the same item too [NVForever menu/model.rs `Command::Use`, its
    /// events script.rs `observe_inventory`: what came off first].
    pub fn wear_lot(&mut self, id: u32, lot: crate::gamebarter::Lot) -> Option<String> {
        use fnv_game::game::event;
        let GameLayer::Running(g, ..) = self else { return None };
        let (me, item) = (FormId::PLAYER_REF, FormId(id));
        let name = g.world.forms.get(item).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(item));
        let e = match g.world.equip_at(me, item, crate::gamebarter::pick(lot)) {
            Ok(e) => e,
            Err(fnv_sim::world::SimError::NoPowerArmorTraining(_)) => {
                fnv_game::functions::refuse_power_armor(g);
                return Some(crate::gamewords::said(g, "sCantEquipPowerArmor", "Power armor training is required to equip this item."));
            }
            Err(fnv_sim::world::SimError::Broken(_)) => return Some(crate::gamewords::said(g, "sCantEquipBrokenItem", "Broken items cannot be equipped until they have been repaired.")),
            Err(e) => {
                crate::info!("Pip-Boy: {name}: {e}");
                return Some(crate::gamewords::said(g, "sCantEquipGeneric", "You cannot use this item."));
            }
        };
        for &off in &e.unequipped {
            g.item_event(me, off, event::ON_UNEQUIP, Some(fnv_script::vm::Value::Ref(me.0)));
        }
        g.equip_events(me, item, e.consumed);
        g.sync_actor_effects(me);
        Some(format!("{{Equipped %s|{name}}}"))
    }

    /// Whether the player wears or holds an item.
    pub fn is_equipped(&self, id: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&FormId(id)))
    }

    /// Whether NVForever's player has any weapon equipped.
    pub fn holds_weapon(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped_iter().any(|w| g.world.forms.item(w).is_some_and(|d| d.kind == fnv_sim::forms::ItemKind::Weapon)))
    }

    /// The weapon NVForever's player has equipped.
    pub fn equipped_weapon(&self) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let inv = g.world.peek(FormId::PLAYER_REF)?.inventory.as_ref()?;
        let held = inv.equipped_iter().find(|w| g.world.forms.item(*w).is_some_and(|d| d.kind == fnv_sim::forms::ItemKind::Weapon)).map(|w| w.0);
        held
    }

    /// Display name of item `id`, if known.
    pub fn item_name(&self, id: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let item = FormId(id);
        let name = g.world.forms.get(item).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(item));
        (!name.trim().is_empty()).then_some(name)
    }

    /// Drops `n` units of `id` from the player's inventory (respecting quest-item / non-droppable
    /// rules in FNV), unequipping first if the last equipped copy is dropped.
    pub fn drop_item(&mut self, id: u32, n: i32, lot: Option<(crate::gamebarter::Lot, bool)>) -> Result<(String, Vec<u32>), String> {
        let GameLayer::Running(g, ..) = self else { return Err("Not in game.".into()) };
        let item = FormId(id);
        let forms = g.world.forms;
        let Some(def) = forms.item(item) else {
            return Err("Cannot drop that.".into());
        };
        if item == CAPS {
            return Err("Bottle caps cannot be dropped.".into());
        }
        if def.non_playable || g.world.is_quest_item(item) || g.weapon_cant_drop(item) {
            return Err("Quest items cannot be dropped.".into());
        }
        let count = g.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0);
        if count <= 0 {
            return Err("None carried.".into());
        }
        let name = forms.get(item).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(item));
        let equipped = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&item));
        if lot.map_or(count <= n && equipped, |l| l.1) {
            if let Some(edid) = forms.get(item).and_then(|f| f.edid.clone()) {
                let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
                let _ = g.run_source(&format!("player.UnequipItem {edid}"), ctx);
            }
        }
        // Put down beside the player, with its condition and mods [NVForever menu/model.rs,
        // Command::Drop].
        let units = lot.map_or(fnv_sim::inventory::Pick::ANY, |l| crate::gamebarter::pick(l.0));
        match g.world.player_drop_item_at(item, n.clamp(1, count), units) {
            Ok(made) if !made.is_empty() => {
                crate::gamecrime::dropped(g, item);
                Ok((if n > 1 { format!("{{Dropped %s|{name} ({n})}}") } else { format!("{{Dropped %s|{name}}}") }, made.iter().map(|r| r.0).collect()))
            }
            _ => Err(format!("{name}: {{Cannot drop that.}}")),
        }
    }

    /// Keeps NVForever's equipped weapon in sync when the player switches from hotkeys or the weapon wheel.
    pub fn sync_equipped_weapon(&mut self, id: u32) {
        let GameLayer::Running(g, ..) = self else { return };
        let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
        if id == 0 || id == 0x0000_01F4 {
            let unequip: Vec<String> = g.world.peek(FormId::PLAYER_REF)
                .and_then(|s| s.inventory.as_ref())
                .map(|inv| {
                    inv.equipped().into_iter()
                        .filter(|&w| g.world.forms.item(w).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon))
                        .filter_map(|w| g.world.forms.get(w).and_then(|f| f.edid.clone()))
                        .collect()
                })
                .unwrap_or_default();
            for edid in unequip {
                let _ = g.run_source(&format!("player.UnequipItem {edid}"), ctx);
            }
            return;
        }
        let item = FormId(id);
        let on = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&item));
        if !on && g.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0) > 0 {
            if let Some(edid) = g.world.forms.get(item).and_then(|f| f.edid.clone()) {
                let _ = g.run_source(&format!("player.EquipItem {edid}"), ctx);
            }
        }
    }

    /// The player's health and its maximum.
    pub fn player_health(&mut self) -> Option<(f32, f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (h, m) = g.health_of(FormId::PLAYER_REF);
        Some((h as f32, m as f32))
    }

    /// The player took `damage` from `attacker` (an NPC's shot or bite).
    pub fn hurt_player(&mut self, attacker: Option<u32>, damage: f32) {
        if let GameLayer::Running(g, ..) = self {
            let info = fnv_game::combat::HitInfo { attacker: attacker.map(FormId), ..Default::default() };
            g.hit(FormId::PLAYER_REF, damage as f64, info);
        }
    }

    /// The player is back after dying: alive, health whole.
    pub fn revive_player(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.resurrect(FormId::PLAYER_REF, false);
            g.restore_health(FormId::PLAYER_REF);
        }
    }

    /// The player's shot hit actor `target` for `damage` (New Vitas's weapon damage with the
    /// body part's multiplier): NVForever takes it (its health, its death, the XP).
    pub fn player_hit(&mut self, target: u32, weapon: u32, damage: f32, head: bool, sneak: bool) -> Option<HitView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let info = fnv_game::combat::HitInfo {
            attacker: Some(FormId::PLAYER_REF),
            weapon: (weapon != 0).then_some(FormId(weapon)),
            // BPND part codes: 0 the torso, 1 the head [documented: GECK wiki Body Part Data].
            location: if head { 1 } else { 0 },
            sneak_attack: sneak,
            base_weapon_damage: damage as f64,
            ..Default::default()
        };
        crate::gamecombat::hit_magic(g, FormId::PLAYER_REF, (weapon != 0).then_some(FormId(weapon)), FormId(target));
        let r = g.hit(FormId(target), damage as f64, info);
        Some(HitView { health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32 })
    }

    /// The player's weapon out or put away (IsWeaponOut for the scripts, NPCs' reactions).
    pub fn set_player_weapon_out(&mut self, out: bool) {
        if let GameLayer::Running(g, ..) = self {
            g.set_weapon_out(FormId::PLAYER_REF, out);
        }
    }

    /// The player's level and XP.
    pub fn level_view(&self) -> Option<LevelView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let s = fnv_game::experience::standing(g);
        Some(LevelView { level: s.level, max: s.max, xp: s.xp, this: s.this, next: s.next, due: fnv_game::experience::level_up_due(g) })
    }

    /// The level-up menu, when a level is due (and nobody fights or looks for the player:
    /// `experience::hunters`) or a script opened it; not over another menu.
    /// `meter_ready`: the XP meter's level-up sound played long enough ago
    /// (`nvv_game::xpmeter::Meter::menu_ready`); a script's menu does not wait for it.
    pub fn begin_level_up(&mut self, meter_ready: bool) -> Option<crate::gamelevelup::LevelUp> {
        let GameLayer::Running(g, ..) = self else { return None };
        let asked = match g.menu {
            Some(code) => code == fnv_game::game::menus::LEVEL_UP,
            None => meter_ready && fnv_game::experience::level_up_due(g) && fnv_game::experience::hunters(g) == 0,
        };
        asked.then(|| crate::gamelevelup::LevelUp::begin(g))
    }
}

/// The menus New Vitas' container screen and Pip-Boy stand in for ([`GameLayer::page_menu`]).
const PAGES: [u16; 4] = {
    use fnv_game::game::menus::{CONTAINER, INVENTORY, MAP, STATS};
    [CONTAINER, INVENTORY, STATS, MAP]
};

/// An open menu's code, and of a message box or a tutorial which one it is.
pub type MenuShown = (u16, Option<fnv_game::game::BoxIdentity>);

/// A menu NVForever has open over the game (a script's message box, a tutorial, another
/// menu): what the screen shows and its buttons (index, label).
pub struct MenuView {
    pub code: u16,
    /// Which one it is ([`GameLayer::menu_shown`]).
    pub of: MenuShown,
    pub title: String,
    pub text: String,
    pub buttons: Vec<(usize, String)>,
    /// A reputation's box: fame against infamy, for its face.
    pub standing: Option<std::cmp::Ordering>,
}

impl GameLayer {
    /// The menu NVForever has open: another box or tutorial page is another one.
    pub fn menu_shown(&self) -> Option<MenuShown> {
        let GameLayer::Running(g, ..) = self else { return None };
        let code = g.menu?;
        Some((code, match code {
            fnv_game::game::menus::MESSAGE => g.front_box_identity(),
            fnv_game::game::menus::TUTORIAL => g.tutorial.first().map(|&m| (m, None)),
            _ => None,
        }))
    }

    /// The menu NVForever has open, if any (not its level-up menu: New Vitas draws that one).
    /// While one is open NVForever holds its game, conversations included (2026-11-28: a
    /// conversation's greeting never ended on the Vita).
    pub fn open_menu(&self) -> Option<MenuView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let code = g.menu?;
        // Menus New Vitas draws itself: the level-up, barter, recipe, repair service and Caravan menus, the companion
        // wheel (`crate::gamewheel`) and the Sleep/Wait menu (`World::wait_frame`; opened in
        // the game only for its scripts' MenuMode 1012 blocks: shown as a box "(menu 1012)"
        // over the Vita's own Wait menu, device 2026-12-01).
        if code == fnv_game::game::menus::LEVEL_UP || code == fnv_game::game::menus::BARTER || code == fnv_game::crafting::RECIPE_MENU || code == fnv_game::companion_wheel::MENU_CODE || code == fnv_game::game::menus::SLEEP_WAIT || code == fnv_game::repair::REPAIR_SERVICES_MENU || code == fnv_game::caravan::MENU_CODE || PAGES.contains(&code) {
            return None;
        }
        // The perks' choice list for an activation is drawn by New Vitas (`crate::gameact`).
        if code == fnv_game::game::menus::MESSAGE && g.activate_menu.is_some() && g.boxes.is_empty() {
            return None;
        }
        let of = self.menu_shown()?;
        let shown = |m: FormId| -> (String, String, Vec<String>) {
            // A page that tells of the mouse has a twin for the pad.
            let m = Some(FormId(nvv_game::control_text::pad_page(m.0))).filter(|m| g.data.messages.contains_key(m)).unwrap_or(m);
            let d = g.data.messages.get(&m);
            let title = d.and_then(|d| d.title.clone()).unwrap_or_default();
            let text = d.and_then(|d| d.text.clone()).map(|t| crate::gamelayer::shown_text(g, &nvv_game::control_text::pad_words(m.0, &t))).unwrap_or_default();
            (title, text, d.map(|d| d.buttons.clone()).unwrap_or_default())
        };
        if code == fnv_game::game::menus::MESSAGE {
            // The box on screen is the first of the queue (`Game::boxes`); its buttons are
            // asked only when it is the box waiting for an answer (`Game::message_box`),
            // else it shows OK (2026-11-28: answering the waiting box behind an OK box left
            // the OK box up for ever: Old World Blues' second message, 76 times).
            if let Some(&front) = g.boxes.first() {
                if let Some((title, text, standing)) = crate::gamecrime::reputation_box(g, front) {
                    return Some(MenuView { code, of, title, text, buttons: vec![(0, "OK".to_string())], standing: Some(standing) });
                }
                let (title, text, labels) = shown(front);
                let mut buttons: Vec<(usize, String)> = match &g.message_box {
                    Some(mb) if mb.message == front => labels.into_iter().enumerate().filter(|(i, _)| !mb.hidden.contains(i)).map(|(i, l)| (i, g.expand_codes(&l))).collect(),
                    _ => Vec::new(),
                };
                if buttons.is_empty() {
                    buttons.push((0, "OK".to_string()));
                }
                return Some(MenuView { code, of, title, text, buttons, standing: None });
            }
        }
        if code == fnv_game::game::menus::TUTORIAL {
            if let Some(&m) = g.tutorial.first() {
                let (title, text, _) = shown(m);
                return Some(MenuView { code, of, title, text, buttons: vec![(0, "OK".to_string())], standing: None });
            }
        }
        Some(MenuView { code, of, title: String::new(), text: format!("(menu {code})"), buttons: vec![(0, "Close".to_string())], standing: None })
    }

    /// The original's menu that one of New Vitas' own pages stands in for, open or none, told
    /// to the game each frame: the scripts' `MenuMode` blocks run while it is open, and a
    /// message they show comes over the Pip-Boy or waits for the container to close, by
    /// NVForever's rules (`Game::open_menu`, `Game::show_message`).
    pub fn page_menu(&mut self, open: Option<u16>) {
        let GameLayer::Running(g, ..) = self else { return };
        let ours = |m: Option<u16>| m.is_some_and(|m| PAGES.contains(&m));
        match open {
            // Another tab of the Pip-Boy: the page left closes.
            Some(code) if g.menu.is_none() || ours(g.menu) => {
                if !g.set_pipboy_menu(code) {
                    g.open_menu(code);
                }
            }
            Some(_) => {}
            None => {
                if let Some(under) = g.menu_under.filter(|&m| ours(Some(m))) {
                    g.engine_menu_closed(under);
                }
                if ours(g.menu) {
                    g.close_menu();
                }
            }
        }
    }

    /// A button of NVForever's open menu. Its script reads the answer before the menu closes.
    pub fn menu_button(&mut self, view: &MenuView, index: usize) -> String {
        match self.answer_script_menu(view.code, index) {
            Ok(()) => format!("Game layer: menu {} answered with button {index}", view.code),
            Err(error) => format!("Game layer: menu {} rejected button {index} ({error})", view.code),
        }
    }

    /// Whether NVForever has `r` fighting the player (a combat state with the player as
    /// one of its targets).
    pub fn fights_player(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.awareness.actors.get(&FormId(r)).is_some_and(|a| a.state.in_combat() && a.targets.contains_key(&FormId::PLAYER_REF))
    }

    /// The weapon NVForever's actor `r` holds (its equipped weapon).
    pub fn held_weapon(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let inv = g.world.peek(FormId(r)).and_then(|s| s.inventory.as_ref())?;
        inv.equipped().into_iter().find(|id| g.world.forms.item(*id).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon)).map(|id| id.0)
    }
}

impl GameLayer {
    /// A game setting's number (its default when the load order sets none).
    pub fn setting(&self, name: &str, default: f64) -> f64 {
        match self {
            GameLayer::Running(g, ..) => g.setting_number(name, default),
            _ => default,
        }
    }

    /// The player's Action Points by NVForever's rules (Agility, perks, level).
    pub fn player_ap(&mut self) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let ap = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::ACTION_POINTS) as f32;
        (ap > 0.0).then_some(ap)
    }
}
