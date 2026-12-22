// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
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
