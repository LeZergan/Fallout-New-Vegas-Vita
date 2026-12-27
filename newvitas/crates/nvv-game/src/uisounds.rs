// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The interface's own sounds (SOUN records of FalloutNV.esm, cooked by
//! `nvv-actors --soun`, its `OWN` list) and when the Pip-Boy plays them.

/// A quest added (HUDMainMenu, its quest name's kind 0) and a place discovered (kind 3,
/// QuestUpdateManager::SetCustomQuestText with "UIPopUpQuestNew"), interface/menus/hudmainmenu.cpp.
pub const QUEST_NEW: u32 = 0x0001_EA39;
/// A quest completed or failed (the other kinds, same function).
pub const QUEST_COMPLETE: u32 = 0x0002_2582;
/// Each objective shown or completed (HUDMainMenu::HandleReminderFade @fnv 0x0077b430).
pub const QUEST_UPDATE: u32 = 0x0004_FB02;
/// Karma gained and lost (PlayerCharacter::RewardKarma @fnv 0x0094fd30).
pub const KARMA_UP: u32 = 0x0005_B53F;
pub const KARMA_DOWN: u32 = 0x0005_B540;
/// The Pip-Boy raised (InterfaceManager) and lowered (FORenderedMenu), its hum while up and
/// its crackle (FORenderedMenu::TriggerBurst @fnv 0x007fb150).
pub const PIPBOY_UP: u32 = 0x0001_D2C5;
pub const PIPBOY_DOWN: u32 = 0x0001_D2C6;
pub const PIPBOY_HUM: u32 = 0x0001_8E9C;
pub const PIPBOY_STATIC: u32 = 0x0001_8E9D;
/// Its pages, sub-tabs and lists [NVForever nvf-play pipboy/sounds.rs].
pub const PIPBOY_MODE: u32 = 0x0001_CB4C;
pub const PIPBOY_TAB: u32 = 0x0001_4E21;
pub const PIPBOY_SCROLL: u32 = 0x0001_4E22;
/// Its light (PlayerCharacter, ai/playercharacter.cpp).
pub const LIGHT_ON: u32 = 0x0002_596D;
pub const LIGHT_OFF: u32 = 0x0002_596E;
/// Take All (ContainerMenu, interface/menus/containermenu.cpp).
pub const TAKE_ALL: u32 = 0x0002_5789;
/// A message box coming up (MessageMenu::LoadNextMessage @fnv 0x007a92e0).
pub const MESSAGE_WINDOW: u32 = 0x0002_6E6D;
/// UIPopUpMessageGeneral: a limb crippled by the player (@fnv 0x008b9240), worn gear
/// (@fnv 0x00891360) [its unnamed sound there taken for the same].
pub const MESSAGE_GENERAL: u32 = 0x0002_2E14;
/// A station first heard (FalloutRadio::UpdateStations @fnv 0x00833d00).
pub const RADIO_FOUND: u32 = 0x0005_632F;
/// An ingestible's effects over, an addiction (magic/magictarget.cpp).
pub const CHEMS_WORE_OFF: u32 = 0x0003_DC5E;
pub const CHEMS_ADDICTED: u32 = 0x0003_DC5D;

/// The casinos' games and Caravan: the SOUN each menu names (GAMECaravan*, GAMEBlackJack*,
/// GAMERoulette*, GAMESlots*; interface/menus/caravanmenu.cpp, blackjackmenu.cpp,
/// roulettemenu.cpp, slotmachinemenu.cpp).
pub const CHIPS: u32 = 0x0017_1BE0;
pub const CARAVAN_LOSE: u32 = 0x0016_9961;
pub const CARAVAN_WIN: u32 = 0x0016_995E;
pub const CARAVAN_START: u32 = 0x0016_995D;
pub const CARAVAN_SWITCH_CARD: u32 = 0x0016_995C;
pub const CARAVAN_REMOVE: u32 = 0x0016_995B;
pub const CARAVAN_NAVIGATE: u32 = 0x0016_995A;
pub const CARAVAN_FUNDS: u32 = 0x0016_9959;
pub const CARAVAN_CHANGE_DECK: u32 = 0x0016_9956;
pub const CARAVAN_ADD_TO_TRACK: u32 = 0x0016_9955;
pub const CARAVAN_ADD_REMOVE: u32 = 0x0016_9954;
pub const CARAVAN_PLACED: u32 = 0x0016_9953;
pub const CARAVAN_TOGGLE_TRACK: u32 = 0x0016_995F;
pub const CARAVAN_INVALID: u32 = 0x0016_9960;
pub const BLACKJACK_LOSE: u32 = 0x0015_4022;
pub const BLACKJACK_WIN: u32 = 0x0015_4021;
pub const BLACKJACK_FLIP: u32 = 0x0014_AEF4;
pub const BLACKJACK_BET_DOWN: u32 = 0x0014_AEF3;
pub const BLACKJACK_BET_UP: u32 = 0x0014_AEF2;
pub const BLACKJACK_SHUFFLE: u32 = 0x0014_AEF1;
pub const BLACKJACK_COLLECT: u32 = 0x0014_AEEF;
pub const BLACKJACK_DEAL: u32 = 0x0014_AEEE;
pub const ROULETTE_BET_UP: u32 = 0x0015_19E7;
pub const ROULETTE_BET_DOWN: u32 = 0x0015_19E6;
pub const ROULETTE_WIN: u32 = 0x0015_19E5;
pub const ROULETTE_VALID: u32 = 0x0015_19E4;
pub const ROULETTE_INVALID: u32 = 0x0015_19E3;
pub const ROULETTE_SPIN: u32 = 0x0015_19E2;
pub const SLOTS_ACTIVATE: u32 = 0x0014_D3EB;
pub const SLOTS_LOSE: u32 = 0x0014_89FA;
pub const SLOTS_JACKPOT: u32 = 0x0014_89DA;
pub const SLOTS_WIN_MED: u32 = 0x0014_89D9;
pub const SLOTS_WIN_SMALL: u32 = 0x0014_89D8;
pub const SLOTS_BET_DOWN: u32 = 0x0014_89D7;
pub const SLOTS_LEVER: u32 = 0x0014_89D3;
/// One louder for each bet raised in a row, then again from the first.
pub const SLOTS_BET_UP: [u32; 3] = [0x0014_89D4, 0x0014_89D5, 0x0014_89D6];

/// The chance that opening the Pip-Boy or changing its page crackles (the callers of
/// TriggerBurst: forenderedmenu.cpp, statsmenu.cpp, mapmenu.cpp, inventorymenu.cpp).
pub const STATIC_CHANCE: f32 = 0.5;

/// What the Pip-Boy showed last: its heading, sub-tab and picked row; None while down.
pub type Shown = Option<(usize, usize, usize)>;

/// The sound for what changed on the Pip-Boy, and whether it may crackle.
pub fn pipboy(before: Shown, now: Shown) -> Option<(u32, bool)> {
    match (before, now) {
        (None, Some(_)) => Some((PIPBOY_UP, true)),
        (Some(_), None) => Some((PIPBOY_DOWN, false)),
        (Some(a), Some(b)) if a.0 != b.0 => Some((PIPBOY_MODE, true)),
        (Some(a), Some(b)) if a.1 != b.1 => Some((PIPBOY_TAB, true)),
        (Some(a), Some(b)) if a.2 != b.2 => Some((PIPBOY_SCROLL, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipboy_sounds_for_what_changed() {
        assert_eq!(pipboy(None, None), None);
        assert_eq!(pipboy(None, Some((0, 0, 0))), Some((PIPBOY_UP, true)));
        assert_eq!(pipboy(Some((0, 0, 0)), Some((0, 0, 0))), None);
        assert_eq!(pipboy(Some((0, 2, 5)), Some((1, 0, 0))), Some((PIPBOY_MODE, true)));
        assert_eq!(pipboy(Some((1, 0, 5)), Some((1, 1, 0))), Some((PIPBOY_TAB, true)));
        assert_eq!(pipboy(Some((1, 1, 0)), Some((1, 1, 1))), Some((PIPBOY_SCROLL, false)));
        assert_eq!(pipboy(Some((1, 1, 1)), None), Some((PIPBOY_DOWN, false)));
    }
}
