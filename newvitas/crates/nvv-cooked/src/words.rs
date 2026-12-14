//! The interface's words and the game settings that hold them, so a translated copy shows its
//! own: the cooker writes the settings to `ui/strings.txt`, `Ui::own` looks a word up here.
//! The names are those the game's menu files use (`menus\main\*.xml`, `menus\globals.xml`).

/// (the English word, the setting).
pub const WORDS: [(&str, &str); 76] = [
    // The Pip-Boy's three headings and their sub-tabs.
    ("STATS", "sStats"),
    ("ITEMS", "sInventoryItems"),
    ("DATA", "sData"),
    ("Status", "sStatsStatus"),
    ("S.P.E.C.I.A.L.", "sStatsSpecial"),
    ("Skills", "sStatsSkills"),
    ("Perks", "sStatsPerks"),
    ("General", "sStatsGeneral"),
    ("Weapons", "sInventoryWeapons"),
    ("Apparel", "sInventoryApparel"),
    ("Aid", "sInventoryAid"),
    ("Misc", "sInventoryMisc"),
    ("Ammo", "sInventoryAmmo"),
    ("Local Map", "sLocalMapTabText"),
    ("World Map", "sWorldMapTabText"),
    ("Quests", "sQuestsTabText"),
    ("Radio", "sCommsTabText"),
    // The headlines' figures.
    ("LVL", "sStatsLVLAbbrev"),
    ("HP", "sStatsHP"),
    ("AP", "sStatsAP"),
    ("XP", "sStatsXP"),
    ("Wg", "sInventoryWeight"),
    ("DT", "sInventoryDamageThreshold"),
    ("Caps", "sInventoryCaps"),
    // The Status page.
    ("CND", "sStatsCNDAbbrev"),
    ("RAD", "sStatsRADAbbrev"),
    ("EFF", "sStatsEFFAbbrev"),
    ("H2O", "sStatsH20Abbrev"),
    ("FOD", "sStatsFODAbbrev"),
    ("SLP", "sStatsSLPAbbrev"),
    ("LMB", "sStatsLMBAbbrev"),
    ("RAD RESIST", "sStatsRadResist"),
    ("Switch Limbs", "sSwitchLimbs"),
    ("Level", "sLevelAbbrev"),
    ("Reputation", "sReputationButton"),
    ("None", "sNone"),
    // Karma's alignments.
    ("Very Evil", "sAlignVeryEvil"),
    ("Evil", "sAlignEvil"),
    ("Neutral", "sAlignNeutral"),
    ("Good", "sAlignGood"),
    ("Very Good", "sAlignVeryGood"),
    // An item's card and the ITEMS page's buttons.
    ("DAM", "sInventoryDamage"),
    ("DPS", "sInventoryDamagePerSecond"),
    ("WG", "sInventoryWeightUpper"),
    ("VAL", "sInventoryValue"),
    ("STR", "sInventoryStrReq"),
    ("Repair", "sInventoryRepair"),
    ("Mod", "sInventoryMod"),
    ("Drop", "sInventoryDrop"),
    ("Hotkey", "sInventoryHotKey"),
    ("Back", "sBack"),
    ("No items to repair", "sNoItemsToRepair"),
    // The HUD's sneaking words.
    ("[HIDDEN]", "sSneakHidden"),
    ("[DETECTED]", "sSneakDetected"),
    ("[CAUTION]", "sSneakCaution"),
    ("[DANGER]", "sSneakDanger"),
    // Lock picking and the map.
    ("Bobby Pins", "sPicksRemainingText"),
    ("Travel", "sTravel"),
    ("Lock Level", "sLockLevelText"),
    // The buttons of the other menus.
    ("Accept", "sAccept"),
    ("Exit", "sExit"),
    ("Select", "sSelect"),
    ("Return", "sReturn"),
    ("Target", "sVatsTarget"),
    // The main menu and the pause menu.
    ("CONTINUE", "sContinue"),
    ("NEW", "sNew"),
    ("SAVE", "sSave"),
    ("LOAD", "sLoad"),
    ("SETTINGS", "sSettings"),
    ("QUIT", "sQuit"),
    ("NEW SAVE", "sNewSave"),
    ("Delete", "sDelete"),
    ("YES", "sYes"),
    ("Quit to the main menu?", "sConfirmQuit"),
    ("Delete this game?", "sConfirmDelete"),
    ("NO", "sNo"),
];

/// The setting that holds an English word.
pub fn setting(english: &str) -> Option<&'static str> {
    WORDS.iter().find(|(w, _)| *w == english).map(|(_, k)| *k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_and_setting_is_listed_once() {
        for (i, (w, k)) in WORDS.iter().enumerate() {
            assert!(k.starts_with('s') && !k.contains(['=', ' ']), "{k}");
            assert!(WORDS[..i].iter().all(|(v, l)| v != w && l != k), "{w} {k}");
        }
        assert_eq!(setting("Weapons"), Some("sInventoryWeapons"));
        assert_eq!(setting("Sunny Smiles"), None);
    }
}
