//! The interface's words and the game settings that hold them, so a translated copy shows its
//! own: the cooker writes the settings to `ui/strings.txt`, `Ui::own` looks a word up here.
//! The names are those the game's menu files use (`menus\main\*.xml`, `menus\globals.xml`).

/// (the English word, the setting).
pub const WORDS: [(&str, &str); 197] = [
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
    // The XP meter's word for an earned level.
    ("LEVEL UP", "sLevelUp"),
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
    // The settings page.
    ("Difficulty", "sDifficulty"),
    ("Hardcore Mode", "sHardcore"),
    ("True Iron Sights", "sTrueIronSights"),
    ("Brightness", "sBrightness"),
    ("HUD Color", "sHUDColor"),
    ("Pip-Boy Color", "sPipboyColor"),
    ("HUD Opacity", "sHUDOpacity"),
    ("Crosshair", "sCrosshair"),
    ("General Subtitles", "sGeneralSubtitles"),
    ("Dialogue Subtitles", "sDialogSubtitles"),
    ("Save on Travel", "sSaveOnTravel"),
    ("Save on Wait", "sSaveOnWait"),
    ("Save on Rest", "sSaveOnRest"),
    ("Master", "sMasterVolume"),
    ("Effects", "sEffectsVolume"),
    ("Footsteps", "sFootstepsVolume"),
    ("Voice", "sVoiceVolume"),
    ("Music", "sMusicVolume"),
    ("Gameplay", "sGameplay"),
    ("Display", "sDisplay"),
    ("Audio", "sAudio"),
    ("Controls", "sControls"),
    ("On", "sOn"),
    ("Off", "sOff"),
    ("Large", "sLarge"),
    ("Medium", "sMedium"),
    ("Small", "sSmall"),
    ("Amber", "sAmber"),
    ("Green", "sGreen"),
    ("Blue", "sBlue"),
    ("White", "sWhite"),
    ("Red", "sRed"),
    ("Normal", "sNormal"),
    // Notices and saves.
    ("No bobby pins", "sNoLockPick"),
    ("Out of bobby pins", "sOutOfLockpicks"),
    ("The lock is broken", "sLockBroken"),
    ("Locked", "sLocked"),
    ("Terminal locked", "sTerminalLocked"),
    ("Locked out", "sHackingLockout3"),
    ("This lock requires a Lockpick skill of %d to pick.", "sLockpickSkillTooLow"),
    ("No ammunition left", "sVATSMessageNoAmmo"),
    ("Low", "sVATSMessageLowAP"),
    ("Your weapon has broken.", "sWeaponBreak"),
    ("Your weapon is in very poor condition.", "sWeaponLowCond"),
    ("Health is full", "sFullHealth"),
    ("Stimpak", "sStimpak"),
    ("Empty", "sEmpty"),
    ("Cannot save now", "sCantSaveNow"),
    ("Save successful.", "sSaveSuccessful"),
    ("No saves", "sNoSaves"),
    ("added", "sAddItemtoInventory"),
    ("removed", "sRemoveItemfromInventory"),
    ("Overwrite this game?", "sConfirmSave"),
    ("New Game", "sNewGame"),
    ("All unsaved data will be lost.", "sConfirmWarning"),
    ("Autosave", "sMenuDisplayAutosaveName"),
    ("Quicksave", "sMenuDisplayQuicksaveName"),
    ("Save", "sMenuDisplaySave"),
    ("Loading...", "sLoading"),
    ("Time played", "sPlayTime"),
    // The casinos and Caravan.
    ("Chips:", "sChipCountText"),
    ("Bet", "sBetText"),
    ("Hit", "sHitText"),
    ("Stay", "sStayText"),
    ("Double", "sDoubleDownText"),
    ("Split", "sSplitText"),
    ("Surrender", "sSurrenderText"),
    ("Deal", "sDealText"),
    ("Place bet", "sPlaceBetText"),
    ("Remove bet", "sRemoveBetText"),
    ("Spin", "sSpinText"),
    ("Total bet:", "sTotalBetText"),
    ("You win", "sYouWin"),
    ("You lose", "sYouLose"),
    ("You break even", "sYouBreakEvenText"),
    ("red", "sRedText"),
    ("black", "sBlacktext"),
    ("You don't have enough caps.", "sNotEnoughCaps"),
    ("Play Caravan", "sPlayCaravanText"),
    ("Ante:", "sCurrentAnteText"),
    ("The pot:", "sAntePotText"),
    ("Match", "sAutoMatchText"),
    ("Random", "sRandom"),
    ("Cards in the deck:", "sCardsInDeckText"),
    ("All cards:", "sTotalCardsText"),
    ("You need at least 30 cards to play Caravan.", "sCardCountText"),
    ("Win/Loss:", "sWinLossText"),
    ("Total wins/losses:", "sCaravanWinLossText"),
    ("Winnings:", "sCaravanWinningsText"),
    ("Losses:", "sCaravanLossesText"),
    ("Biggest pot won:", "sCaravanBiggestAnteText"),
    ("Select card", "sSelectCardText"),
    ("Place card", "sPlaceCardText"),
    ("Discard card", "sDiscardCardText"),
    ("Discard track", "sDiscardTrackText"),
    ("You win!", "sCaravanYouWinText"),
    ("You lose!", "sCaravanYouLoseText"),
    ("If you leave now you lose your wager.", "sQuitCaravanText"),
    // A repairer's screen and the terminals.
    ("Cannot repair past %.0f%s", "sCantRepairPastMax"),
    ("Cost: %d caps", "sRepairCost"),
    ("Repair Skill", "sRepairSkill"),
    ("Repair All (%d)", "sRepairAllItems"),
    ("This terminal needs %s at %d.", "sHackIneligible"),
    ("Requires a key", "sLockLevelNameImpossible"),
    ("Companion Commands", "sCWheelTitle"),
    ("Courier", "sDefaultPlayerName"),
    ("Current bet:", "sCurrentBetText"),
    ("Net:", "sNetTotalText"),
    ("Leave the game", "sForfeitGameText"),
    ("Increase bet", "sIncreaseBetText"),
    ("Decrease bet", "sDecreaseBetText"),
    ("Raise", "sRaiseText"),
    ("Funds:", "sTotalFundsText"),
    ("REPAIR", "sRepairServicesTitle"),
    ("ENTER PASSWORD NOW", "sHackingHeader2"),
    ("ATTEMPT(S) LEFT:", "sHackingHeader3"),
    ("Exact match!", "sHackingGranted"),
    ("!!! WARNING: LOCKOUT IMMINENT !!!", "sHackingWarning"),
    ("Close", "sCloseButton"),
    ("RAD/SEC", "sRadsPerSecond"),
];

/// The setting that holds an English word.
pub fn setting(english: &str) -> Option<&'static str> {
    WORDS.iter().find(|(w, _)| *w == english).map(|(_, k)| *k)
}

/// New Vitas's own words that no setting of the game holds (its extra options, hints and
/// notices), in Russian: the copy's language is known from its settings (`Ui::own`).
pub const RUSSIAN: [(&str, &str); 173] = [
    ("You cannot wait here.", "Здесь нельзя ждать."),
    ("You cannot wait while swimming.", "Нельзя ждать в воде."),
    ("You cannot wait while falling.", "Нельзя ждать во время падения."),
    ("You cannot wait while taking radiation damage.", "Нельзя ждать, получая дозу радиации."),
    ("You cannot wait while trespassing.", "Нельзя ждать на чужой территории."),
    ("CREDITS", "Авторы"),
    ("Do you want to travel to", "Вы хотите отправиться в"),
    ("MODS", "Моды"),
    ("IMPORT", "Импорт"),
    ("Pip-Boy List Text", "Текст списков Pip-Boy"),
    ("Look Sensitivity", "Чувствит. обзора"),
    ("Invert Y Axis", "Инверсия оси Y"),
    ("Gyro Aiming", "Прицел гироскопом"),
    ("360 Movement", "Движение на 360"),
    ("DualShock 4 Controller", "Геймпад DualShock 4"),
    ("CROSS Button", "Кнопка CROSS"),
    ("CIRCLE Button", "Кнопка CIRCLE"),
    ("SQUARE Button", "Кнопка SQUARE"),
    ("TRIANGLE Button", "Кнопка TRIANGLE"),
    ("L Button", "Кнопка L"),
    ("R Button", "Кнопка R"),
    ("Very Easy", "Очень легкий"),
    ("Easy", "Легкий"),
    ("Hard", "Тяжелый"),
    ("Very Hard", "Очень тяжелый"),
    ("In game", "В игре"),
    ("Undo", "Отменить"),
    ("Turn", "Поворот"),
    ("Drag the pin / left stick", "Заколка: палец или левый стик"),
    ("The Vita's keyboard", "Клавиатура Vita"),
    ("What is your name?", "Как вас зовут?"),
    ("Your name is now", "Ваше имя:"),
    ("Done", "Готово"),
    ("You are over-encumbered and cannot jump.", "Вы перегружены и не можете прыгать."),
    ("Cannot drop that.", "Это нельзя выбросить."),
    ("Bottle caps cannot be dropped.", "Крышки нельзя выбросить."),
    ("DEHYDRATION", "ОБЕЗВОЖИВАНИЕ"),
    ("HUNGER", "ГОЛОД"),
    ("SLEEP DEPRIVATION", "НЕДОСЫП"),
    ("Fame", "Слава"),
    ("Infamy", "Дурная слава"),
    ("Attach: the mod is used up.", "Установить: модификация будет израсходована."),
    ("On the weapon: take it off and get it back.", "Установлена: снять и вернуть себе."),
    ("BLACKJACK", "БЛЕКДЖЕК"),
    ("ROULETTE", "РУЛЕТКА"),
    ("SLOTS", "ИГРОВОЙ АВТОМАТ"),
    ("CARAVAN", "КАРАВАН"),
    ("Bell", "Колокол"),
    ("BAR", "BAR"),
    ("Seven", "Семерка"),
    ("Lemon", "Лимон"),
    ("Grapes", "Виноград"),
    ("Orange", "Апельсин"),
    ("Cherry", "Вишня"),
    ("blackjack", "блекджек"),
    ("win", "выигрыш"),
    ("push", "ничья"),
    ("lose", "проигрыш"),
    ("bust", "перебор"),
    ("surrendered", "отказ"),
    ("green", "зеленое"),
    ("No rounds loaded", "Оружие не заряжено"),
    ("Used", "Использовано:"),
    ("healing over time", "постепенное лечение"),
    ("COMPLETED", "ВЫПОЛНЕНО"),
    ("Place Marker", "Поставить метку"),
    ("System Save", "Системное сохранение"),
    ("Push", "Ничья"),
    ("That bet cannot be made.", "Такую ставку сделать нельзя."),
    ("That cannot be done now.", "Сейчас это невозможно."),
    ("Take back your bets or spin first.", "Сначала заберите ставки или вращайте колесо."),
    ("You", "Вы"),
    ("your caravan %d.", "ваш караван %d."),
    ("their caravan %d.", "караван соперника %d."),
    ("Ace", "Туз"),
    ("Jack", "Валет"),
    ("Queen", "Дама"),
    ("King", "Король"),
    ("Joker", "Джокер"),
    ("of hearts", "червей"),
    ("of spades", "пик"),
    ("of diamonds", "бубей"),
    ("of clubs", "треф"),
    ("Scrap Metal", "Металлолом"),
    ("a card discarded.", "карта сброшена."),
    ("caravan %d thrown away.", "караван %d сброшен."),
    ("Cards taken off: %d.", "Снято карт: %d."),
    ("The opening is over.", "Вступление окончено."),
    ("Straight-Up", "Номер"),
    ("Street", "Ряд"),
    ("Six Line", "Два ряда"),
    ("Corner", "Угол"),
    ("Basket", "Корзина"),
    ("Top Line", "Верхняя линия"),
    ("Black", "Черное"),
    ("Even", "Четное"),
    ("Odd", "Нечетное"),
    ("1st Dozen", "1-я дюжина"),
    ("2nd Dozen", "2-я дюжина"),
    ("3rd Dozen", "3-я дюжина"),
    ("1st Column", "1-я колонна"),
    ("2nd Column", "2-я колонна"),
    ("3rd Column", "3-я колонна"),
    ("Opponent's move", "Ход соперника"),
    // The player's critical hit notice (NVForever's words; the original's are not in the
    // data).
    ("Critical hit on", "Критическое попадание:"),
    ("Sneak attack critical on", "Критическая скрытая атака:"),
    ("Saving...", "Сохранение..."),
    ("Save failed.", "Не удалось сохранить игру."),
    ("Save failed. Quit anyway?", "Не удалось сохранить игру. Все равно выйти?"),
    ("Load failed. Save missing or damaged.", "Не удалось загрузить: сохранения нет или оно повреждено."),
    ("Waiting for the game's data to import...", "Импорт начнется, когда загрузятся данные игры..."),
    ("Importing", "Импорт:"),
    ("Not imported", "Не импортировано"),
    ("Not in game.", "Игра не идет."),
    ("Quest items cannot be dropped.", "Нельзя выбросить предмет, нужный для задания."),
    ("None carried.", "Такого предмета у вас нет."),
    ("None carried", "Нет при себе"),
    ("None left", "Больше нет"),
    ("No %s", "%s: нет"),
    ("That cannot be repaired", "Это нельзя починить"),
    ("in full condition", "в полном порядке"),
    ("No items to repair with", "нечем чинить"),
    ("Not repaired", "Не починено"),
    ("It could not be mended.", "Починить не удалось."),
    ("That weapon takes no mods", "Для этого оружия нет модификаций"),
    ("Not changed", "Ничего не изменилось"),
    ("Damage", "Урон"),
    ("Ammunition capacity", "Емкость магазина"),
    ("Spread", "Разброс"),
    ("Weight", "Вес"),
    ("Maximum condition", "Прочность"),
    ("Rate of fire", "Скорострельность"),
    ("Zoom increased", "Увеличенное приближение"),
    ("Beams", "Лучи"),
    ("Silenced", "Бесшумность"),
    ("Projectile speed", "Скорость снаряда"),
    ("Every fourth shot is free", "Каждый четвертый выстрел бесплатный"),
    ("Recharge time", "Время перезарядки"),
    ("s", "с"),
    ("AMMO SWAP", "СМЕНА БОЕПРИПАСОВ"),
    ("Ammo Swap", "Смена боеприпасов"),
    ("Equipped %s", "Надето: %s"),
    ("Took off %s", "Снято: %s"),
    ("Dropped %s", "Выброшено: %s"),
    ("HOTKEYS", "БЫСТРЫЙ ВЫБОР"),
    ("ASSIGN HOTKEY", "НАЗНАЧИТЬ КЛАВИШУ"),
    ("Cancel", "Отмена"),
    ("Choose", "Выбрать"),
    ("Put in", "Поставить"),
    ("Fill", "Заполнить"),
    ("Touch: tap, drag", "Экран: касание"),
    ("Touch: drag the item onto a key", "Экран: перетащите предмет на клавишу"),
    ("Key 2 is Ammo Swap", "Клавиша 2: смена боеприпасов"),
    ("No other ammunition", "Других боеприпасов нет"),
    ("No ammunition", "Нет боеприпасов"),
    ("Kinds for this weapon", "Видов для этого оружия"),
    ("Carried", "При себе"),
    ("Equipped", "Надето"),
    ("In hand", "В руках"),
    ("Assign", "Назначить"),
    ("Clear", "Очистить"),
    ("Use", "Использовать"),
    ("in the Pip-Boy", "в Pip-Boy"),
    ("Nothing to clear", "Очищать нечего"),
    ("Karma", "Карма"),
    ("KARMA", "КАРМА"),
    ("You have no scrap metal.", "У вас нет металлолома."),
    ("You have no stimpaks.", "У вас нет стимуляторов."),
    ("The companion is already at full health.", "Спутник совершенно здоров."),
    ("No eligible companion response is available.", "Сейчас это невозможно."),
    ("not now", "не сейчас"),
    ("you have won too much and must leave.", "вы выиграли слишком много, вас просят уйти."),
    ("leave this place!", "уходите отсюда!"),
];

/// A word of [`RUSSIAN`].
pub fn russian(english: &str) -> Option<&'static str> {
    RUSSIAN.iter().find(|(w, _)| *w == english).map(|(_, r)| *r)
}

/// A line whose words stand in braces, each put through `own`: `"X) {Repair}   O) {Back}"`. A
/// word may carry what its setting leaves open (`%d`, `%s`, `%.0f`), in order:
/// `"{Cost: %d caps|25}"`. A line without braces is one word as a whole.
pub fn phrase(line: &str, own: impl Fn(&str) -> String) -> String {
    if !line.contains('{') {
        return own(line);
    }
    let mut out = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('{') {
        out += before;
        let Some((inside, next)) = after.split_once('}') else {
            return out + after;
        };
        let mut parts = inside.split('|');
        let mut word = own(parts.next().unwrap_or_default());
        for value in parts {
            let place = ["%d", "%s", "%.0f", "%i"].iter().filter_map(|f| word.find(f).map(|i| (i, f.len()))).min();
            if let Some((i, n)) = place {
                word.replace_range(i..i + n, value);
            }
        }
        out += &word;
        rest = next;
    }
    out + rest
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
        for (i, (w, r)) in RUSSIAN.iter().enumerate() {
            assert!(!r.is_empty() && setting(w).is_none() && RUSSIAN[..i].iter().all(|(v, _)| v != w), "{w}");
            assert_eq!(w.matches('%').count(), r.matches('%').count(), "{w}");
        }
        assert_eq!(setting("Weapons"), Some("sInventoryWeapons"));
        assert_eq!(setting("Sunny Smiles"), None);
    }

    #[test]
    fn a_line_takes_each_word_and_its_values() {
        let own = |w: &str| match w {
            "Back" => "Zurück".to_string(),
            "Cost: %d caps" => "Preis: %d (%s)".to_string(),
            w => w.to_string(),
        };
        assert_eq!(phrase("Back", own), "Zurück");
        assert_eq!(phrase("X) {Repair}   O) {Back}", own), "X) Repair   O) Zurück");
        assert_eq!(phrase("{Cost: %d caps|25|x}.", own), "Preis: 25 (x).");
        assert_eq!(phrase("an {open brace", own), "an open brace");
    }
}
