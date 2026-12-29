//! `nvv-actors --soun`: the sounds scripts play (`PlaySound`, `PlaySound3D`; NVForever
//! `Game::sound_requests`). Every SOUN a script names (a SCRO reference of any record that
//! carries a script: SCPT, the result scripts of quests, dialogue lines, packages,
//! terminals) has its files cooked into `sound/` (`crate::sound_files`: the file, or up to
//! six of its folder's) and is listed in `sound/script_sounds.txt`:
//! `<SOUN> <min> <max> <file,file...>` (the attenuation distances, game units).

use crate::Out;
use fnv_esm::LoadOrder;
use std::collections::{BTreeSet, HashMap};

/// The Geiger counter's bursts, weakest first [NVForever radiation.md §5].
pub const GEIGER: [&str; 3] = ["UIPipBoyRadiationA", "UIPipBoyRadiationB", "UIPipBoyRadiationC"];

/// Other sounds the port plays itself: the Mysterious Stranger's theme as he comes in
/// V.A.T.S. [NVForever vats-mode.md §18.2]; the player's getting on and off furniture
/// (the sounds the clips' text keys name, `actors/player_furniture.txt`); the death's
/// sting (MUSDeath, `fx\mus\mus_death.wav`, the SOUN the default objects' death music
/// falls back to: NVForever default-objects.md, the DOBJ's file is not shipped); the hard
/// landing of a damaging fall (Actor::Move @fnv 0x008a62b0); the heartbeats at low health
/// (PlayerCharacter::DamageModActorValue @fnv 0x0093b7a0); the interface's own
/// (`nvv_game::uisounds`, which cites who plays each).
pub const OWN: [&str; 81] = [
    "UIPopUpMessageGeneral",
    "UIPopUpQuestNew",
    "UIPopUpQuestComplete",
    "UIQuestUpdate",
    "UIKarmaUp",
    "UIKarmaDown",
    "UIPipBoyAccessUp",
    "UIPipBoyAccessDown",
    "UIPipBoyHumLP",
    "UIPipBoyStatic",
    "UIPipBoyMode",
    "UIPipBoyTab",
    "UIPipBoyScroll",
    "UIPipBoyLightOn",
    "UIPipBoyLightOff",
    "UIItemTakeAll",
    "UIPopUpMessageWindow",
    "UIRadioSignalFound",
    "UIHealthChemsWearOff",
    "UIHealthChemsAddicted",
    "UIRepGood",
    "UIRepBad",
    "MUSDeath",
    "UIPopUpExperienceUp",
    "UILevelUpText",
    "UIHealthHeartbeatALP",
    "UIHealthHeartbeatBLP",
    "FSTLandHardHeavy",
    "FSTLandHardLight",
    "MUSMysteriousStrangerA01",
    "MUSMysteriousStrangerA02",
    "NPCHumanBedEnter",
    "NPCHumanBedExit",
    "NPCHumanSleepEnter",
    "NPCHumanSleepExit",
    "NPCHumanSitChairDown",
    "NPCHumanSitChairUp",
    "NPCDocMStandUp",
    "NPCDocPlyStand",
    "NPCHumanSitStoolDown",
    "NPCHumanSitStoolUp",
    "NPCHumanFloorDown",
    "NPCHumanFloorUp",
    "GAMEMiscCollectChips",
    "GAMECaravanLose",
    "GAMECaravanInvalidStackLocation",
    "GAMECaravanToggleTrack",
    "GAMECaravanWin",
    "GAMECaravanStartMatch",
    "GAMECaravanSwitchCard",
    "GAMECaravanRemoveCard",
    "GAMECaravanNavigate",
    "GAMECaravanFundsDrop",
    "GAMECaravanChangeDeck",
    "GAMECaravanAddToTrack",
    "GAMECaravanAddRemove",
    "GAMECaravanConfirmAddToTrack",
    "GAMEBlackJackLose",
    "GAMEBlackJackWin",
    "GAMERouletteIncreaseBet",
    "GAMERouletteDecreaseBet",
    "GAMERouletteWin",
    "GAMERouletteValidBet",
    "GAMERouletteInvalidBet",
    "GAMERouletteSpin",
    "GAMESlotsActivate",
    "GAMEBlackJackCardFlip",
    "GAMEBlackJackDecreaseBet",
    "GAMEBlackJackIncreaseBet",
    "GAMEBlackJackCardShuffle",
    "GAMEBlackJackCardCollect",
    "GAMEBlackJackCardDeal",
    "GAMESlotsLose",
    "GAMESlotsWinJackpot",
    "GAMESlotsWinMed",
    "GAMESlotsWinSmall",
    "GAMESlotsDecreaseBet",
    "GAMESlotsIncreaseBet03",
    "GAMESlotsIncreaseBet02",
    "GAMESlotsIncreaseBet01",
    "GAMESlotsPullLever",
];

pub fn cook(lo: &LoadOrder, out: &mut Out) -> String {
    let mut named: BTreeSet<u32> = BTreeSet::new();
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs {
            let Ok(subs) = r.subrecords() else { continue };
            for s in subs.iter().filter(|s| &s.sig == b"SCRO" && s.data.len() >= 4) {
                let local = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if let Some(g) = lo.to_global(pi, local) {
                    if lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN") {
                        named.insert(g);
                    }
                }
            }
        }
    }
    // The holotapes that play a sound (NOTE type Sound: SNAM names a SOUN; a Voice note's
    // SNAM is its speaker, left out by the type test below).
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"NOTE") {
            let Ok(subs) = r.subrecords() else { continue };
            for s in subs.iter().filter(|s| &s.sig == b"SNAM" && s.data.len() >= 4) {
                let local = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if let Some(g) = lo.to_global(pi, local) {
                    if lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN") {
                        named.insert(g);
                    }
                }
            }
        }
    }
    let mut blasts: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
    // The explosions' two sounds (EXPL DATA bytes 16-19 and 32-35 [documented: xEdit]), for
    // those a script, a trap or a perk sets off: a weapon's are cooked with it.
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"EXPL") {
            let Ok(subs) = r.subrecords() else { continue };
            let Some(d) = subs.iter().find(|s| &s.sig == b"DATA" && s.data.len() >= 36) else { continue };
            let own = lo.to_global(pi, r.header.form_id).map(|g| {
                blasts.insert(g, Vec::new());
                g
            });
            for at in [16, 32] {
                let local = u32::from_le_bytes([d.data[at], d.data[at + 1], d.data[at + 2], d.data[at + 3]]);
                if let Some(g) = lo.to_global(pi, local).filter(|&g| lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN")) {
                    named.insert(g);
                    if let Some(list) = own.and_then(|e| blasts.get_mut(&e)) {
                        list.push(g);
                    }
                }
            }
        }
    }
    // The Geiger counter's three bursts (NVForever radiation.md §5): played by the port
    // itself while the player takes radiation, not by a script.
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"SOUN") {
            let Ok(subs) = r.subrecords() else { continue };
            let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| String::from_utf8_lossy(s.data.split(|b| *b == 0).next().unwrap_or(&[])).to_string());
            if edid.is_some_and(|e| GEIGER.iter().chain(OWN.iter()).any(|g| g.eq_ignore_ascii_case(&e))) {
                if let Some(g) = lo.to_global(pi, r.header.form_id) {
                    named.insert(g);
                }
            }
        }
    }
    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut text = String::new();
    let mut missing = 0;
    for &s in &named {
        match crate::sound_files(lo, out, s, &mut cache, &listing) {
            Some(line) => text.push_str(&format!("{s:08X} {line}\n")),
            None => missing += 1,
        }
    }
    for (e, list) in blasts.iter().filter(|(_, l)| !l.is_empty()) {
        text.push_str(&format!("blast {e:08X}{}\n", list.iter().map(|s| format!(" {s:08X}")).collect::<String>()));
    }
    let dir = out.dir.join("sound");
    std::fs::create_dir_all(&dir).expect("sound folder");
    std::fs::write(dir.join("script_sounds.txt"), &text).expect("script_sounds.txt");
    format!("script sounds: {} SOUN named by scripts, {} cooked, {missing} without a file", named.len(), text.lines().count())
}

/// The records whose `YNAM` / `ZNAM` are the sounds of picking the item up and putting it
/// down [documented: xEdit; NVForever world_sounds.rs, the module notes' "Items"].
pub const ITEM_RECORDS: [&[u8; 4]; 12] = [b"MISC", b"KEYM", b"WEAP", b"ARMO", b"AMMO", b"ALCH", b"BOOK", b"NOTE", b"IMOD", b"CHIP", b"CCRD", b"CMNY"];

/// The sounds of an item that names none [NVForever world_sounds.rs `item_sound`:
/// hypothesis, by their names].
pub const ITEM_GENERIC: [&str; 2] = ["UIItemGenericUp", "UIItemGenericDown"];

/// `nvv-actors --soun`, the items' part: `sound/item_sounds.txt` holds the sounds as
/// `script_sounds.txt` does (`<SOUN> <min> <max> <files>`), then `item <base> <up> <down>`
/// (a SOUN or `-`) for every item that names one, and `generic <up> <down>`.
pub fn cook_items(lo: &LoadOrder, out: &mut Out) -> String {
    let soun = |pi: usize, data: &[u8]| -> Option<u32> {
        let local = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
        lo.to_global(pi, local).filter(|&g| lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN"))
    };
    let mut items: std::collections::BTreeMap<u32, (Option<u32>, Option<u32>)> = Default::default();
    let mut generic = [None, None];
    // The aid items' consume sounds: ALCH `ENIT` bytes 16-19 [documented: xEdit ALCH ENIT
    // `sound_consume`; NVForever nvf-play ui_sounds.rs `consume_sounds`].
    let mut consume: std::collections::BTreeMap<u32, u32> = Default::default();
    // The doors' open sounds (DOOR SNAM), for the load doors, which have no swing to cook
    // [NVForever nvf-play world_sounds.rs `door_open`].
    let mut doors: std::collections::BTreeMap<u32, u32> = Default::default();
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs {
            let sig = &r.header.sig;
            if sig == b"SOUN" {
                let Ok(subs) = r.subrecords() else { continue };
                let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| String::from_utf8_lossy(s.data.split(|b| *b == 0).next().unwrap_or(&[])).to_string());
                if let Some(i) = edid.and_then(|e| ITEM_GENERIC.iter().position(|g| g.eq_ignore_ascii_case(&e))) {
                    generic[i] = lo.to_global(pi, r.header.form_id);
                }
                continue;
            }
            if sig == b"DOOR" {
                let (Ok(subs), Some(g)) = (r.subrecords(), lo.to_global(pi, r.header.form_id)) else { continue };
                match subs.iter().find(|s| &s.sig == b"SNAM").and_then(|s| soun(pi, &s.data)) {
                    Some(s) => doors.insert(g, s),
                    None => doors.remove(&g),
                };
                continue;
            }
            if !ITEM_RECORDS.iter().any(|s| *s == sig) {
                continue;
            }
            let (Ok(subs), Some(g)) = (r.subrecords(), lo.to_global(pi, r.header.form_id)) else { continue };
            // The last plugin's record wins (plugins in load order; it replaces the whole record).
            if sig == b"ALCH" {
                match subs.iter().find(|s| &s.sig == b"ENIT" && s.data.len() >= 20).and_then(|s| soun(pi, &s.data[16..20])) {
                    Some(c) => consume.insert(g, c),
                    None => consume.remove(&g),
                };
            }
            let up = subs.iter().find(|s| &s.sig == b"YNAM").and_then(|s| soun(pi, &s.data));
            let down = subs.iter().find(|s| &s.sig == b"ZNAM").and_then(|s| soun(pi, &s.data));
            if up.is_some() || down.is_some() {
                items.insert(g, (up, down));
            } else {
                items.remove(&g);
            }
        }
    }
    let named: BTreeSet<u32> = items.values().flat_map(|&(u, d)| [u, d]).chain(generic).flatten().chain(consume.values().copied()).chain(doors.values().copied()).collect();
    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut text = String::new();
    let mut cooked = BTreeSet::new();
    for &s in &named {
        if let Some(line) = crate::sound_files(lo, out, s, &mut cache, &listing) {
            text.push_str(&format!("{s:08X} {line}\n"));
            cooked.insert(s);
        }
    }
    let id = |s: Option<u32>| s.filter(|s| cooked.contains(s)).map_or("-".to_string(), |s| format!("{s:08X}"));
    for (&item, &(u, d)) in &items {
        text.push_str(&format!("item {item:08X} {} {}\n", id(u), id(d)));
    }
    for (&door, &s) in doors.iter().filter(|(_, s)| cooked.contains(s)) {
        text.push_str(&format!("door {door:08X} {s:08X}\n"));
    }
    text.push_str(&format!("generic {} {}\n", id(generic[0]), id(generic[1])));
    let eaten = consume.values().filter(|s| cooked.contains(s)).count();
    let dir = out.dir.join("sound");
    std::fs::create_dir_all(&dir).expect("sound folder");
    std::fs::write(dir.join("item_sounds.txt"), &text).expect("item_sounds.txt");
    format!("item sounds: {} items name a sound, {} aid items a consume sound ({eaten} cooked), {} doors an open sound, {} sounds, {} cooked; generic {}", items.len(), consume.len(), doors.len(), named.len(), cooked.len(), if generic.iter().all(Option::is_some) { "found" } else { "missing" })
}
