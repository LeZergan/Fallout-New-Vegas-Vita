//! nvv-loading: the game's loading screens for the Vita, from the player's install: the
//! loading pictures (`textures\interface\loading\loading_desktopNN.dds`), the symbol that
//! turns while the game loads (`glow_loading_VDSGSymbol.dds`, the loading menu's image, as
//! `menus\loading_menu.xml` names it) and the loading screens' texts (LSCR `DESC`).
//!
//! Usage: nvv-loading <Data dir> <cooked dir> [--menu <schema dir>] <plugin>...
//! Writes <cooked dir>/ui/loading/: `screenNN.dds`, `icon.dds`, `tips.txt` (a text a line).
//!
//! With `--menu`, also the main menu's own art in <cooked dir>/ui/menu/, as the original's
//! start menu has it (`menus\options\start_menu.xml`): `slideNN.dds`, the pictures of the
//! loading screens flagged Displays In Main Menu (`fnv_world::loadscreen::main_menu_pictures`,
//! NVForever loading-screens.md §5), `title.dds` (`textures\interface\main\main_title.dds`,
//! its `main_title` image) and `theme.mp3`, the track `Fallout_default.ini` names
//! (`SMainMenuMusicTrack=special\maintitle.mp3`, under `Data\Music`).

use fnv_esm::{LoadOrder, Plugin};

/// The items' pictures the container and barter menus show for the chosen row (NVForever
/// barter-menu.md §2: a 256 × 256 picture, the item's `ICON`): every item record's `ICON`
/// (the last definition winning), each picture written once as `<dir>/<n>.dds`, and
/// `<dir>/index.txt`, a line `<FormID hex> <n>` an item. Also the Pip-Boy STATS lists'
/// pictures and words (NVForever pipboy.md §5.1: AVIF and PERK `FULL`, `ICON`, `DESC`)
/// into `<dir>/stats.txt`, a line `<AVIF|PERK>\t<name>\t<n or ->\t<description>` a record
/// (its line breaks written `\n`).
fn cook_icons(vfs: &fnv_vfs::Vfs, lo: &LoadOrder, dir: &std::path::Path) {
    const ITEMS: [&[u8; 4]; 12] = [b"ALCH", b"AMMO", b"ARMO", b"BOOK", b"CCRD", b"CHIP", b"CMNY", b"IMOD", b"KEYM", b"MISC", b"NOTE", b"WEAP"];
    std::fs::create_dir_all(dir).expect("ui/icons");
    let text_of = |d: &[u8]| nvv_cooked::text::decode_z(d).trim().to_string();
    let mut icon_of: std::collections::BTreeMap<u32, Option<String>> = Default::default();
    let mut named: std::collections::BTreeMap<u32, (&'static str, String, Option<String>, String)> = Default::default();
    for (pi, p) in lo.plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            let stat = match &r.header.sig {
                b"AVIF" => Some("AVIF"),
                b"PERK" => Some("PERK"),
                b"REPU" => Some("REPU"),
                _ => None,
            };
            if stat.is_none() && !ITEMS.iter().any(|s| **s == r.header.sig) {
                return;
            }
            let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
            let Ok(subs) = r.subrecords() else { return };
            let icon = subs.iter().find(|s| &s.sig == b"ICON").map(|s| text_of(&s.data).to_ascii_lowercase().replace('/', "\\")).filter(|i| !i.is_empty());
            match stat {
                Some(kind) => {
                    let full = subs.iter().find(|s| &s.sig == b"FULL").map(|s| text_of(&s.data)).unwrap_or_default();
                    let desc = subs.iter().find(|s| &s.sig == b"DESC").map(|s| text_of(&s.data)).unwrap_or_default();
                    named.insert(id, (kind, full, icon, desc));
                }
                None => {
                    icon_of.insert(id, icon);
                }
            }
        });
    }
    let mut written: std::collections::HashMap<String, Option<usize>> = Default::default();
    let (mut pictures, mut bytes_total) = (0usize, 0usize);
    let mut picture = |icon: &str| -> Option<usize> {
        if let Some(n) = written.get(icon) {
            return *n;
        }
        let path = format!("textures\\{}", icon.trim_start_matches("textures\\"));
        let n = match vfs.read(&path) {
            Some(Ok(b)) => {
                std::fs::write(dir.join(format!("{pictures}.dds")), &b).expect("icon");
                bytes_total += b.len();
                pictures += 1;
                Some(pictures - 1)
            }
            _ => None,
        };
        written.insert(icon.to_string(), n);
        n
    };
    let mut index = String::new();
    let mut missing = 0;
    for (id, icon) in &icon_of {
        let Some(icon) = icon else { continue };
        match picture(icon) {
            Some(n) => index.push_str(&format!("{id:08X} {n}\n")),
            None => missing += 1,
        }
    }
    std::fs::write(dir.join("index.txt"), &index).expect("icons index");
    let mut stats = String::new();
    let mut stat_pictures = 0;
    for (kind, full, icon, desc) in named.values() {
        if full.is_empty() {
            continue;
        }
        let n = icon.as_deref().and_then(&mut picture);
        stat_pictures += usize::from(n.is_some());
        let desc = desc.replace("\r\n", "\n").replace('\n', "\\n").replace('\t', " ");
        stats.push_str(&format!("{kind}\t{}\t{}\t{desc}\n", full.replace('\t', " "), n.map_or("-".to_string(), |n| n.to_string())));
    }
    // The karma's five pictures [NVForever pipboy.md, General: `karma_evil`, `_bad`,
    // `_neutral`, `_good`, `_saintly`; engine stats::karma_picture's folder].
    for k in ["karma_evil", "karma_bad", "karma_neutral", "karma_good", "karma_saintly"] {
        let n = picture(&format!("interface\\icons\\pipboyimages\\karma icons\\{k}.dds"));
        stat_pictures += usize::from(n.is_some());
        stats.push_str(&format!("KARMA\t{k}\t{}\t\n", n.map_or("-".to_string(), |n| n.to_string())));
    }
    std::fs::write(dir.join("stats.txt"), &stats).expect("stats words");
    println!("item pictures: {} items, {pictures} pictures ({:.1} MiB), {missing} items' pictures missing", index.lines().count(), bytes_total as f64 / 1048576.0);
    println!("STATS pictures and words: {} AVIF and PERK records, {stat_pictures} with a picture", stats.lines().count());
}

/// Cuts pictures out of the shared atlas (`textures\interface\interfaceshared.tai`: a line
/// a picture, its file name, then the atlas's file, a number, a type, the left and top, a
/// depth and the width and height as parts of the atlas [documented: the file's heading;
/// NVForever interface.rs `atlas_index`]) into `<dir>/<out>.rgba`. How many were written.
fn cut_atlas_pieces(vfs: &fnv_vfs::Vfs, dir: &std::path::Path, pieces: &[(&str, &str)]) -> usize {
    cut_atlas_from(vfs, dir, pieces, None, 1)
}

/// As [`cut_atlas_pieces`], the atlas's picture read from `given` instead when there is one
/// (a mod's copy of it, of any size: the `.tai` gives parts of it), each piece `shrink`
/// times smaller (box-averaged).
fn cut_atlas_from(vfs: &fnv_vfs::Vfs, dir: &std::path::Path, pieces: &[(&str, &str)], given: Option<&[u8]>, shrink: u32) -> usize {
    let Some(Ok(tai)) = vfs.read("textures\\interface\\interfaceshared.tai") else {
        println!("  missing: textures\\interface\\interfaceshared.tai");
        return 0;
    };
    let tai = String::from_utf8_lossy(&tai);
    let mut written = 0;
    for (name, out) in pieces {
        let Some(line) = tai.lines().map(str::trim).find(|l| l.split(['\\', '/', '\t', ' ']).any(|p| p.eq_ignore_ascii_case(name))) else {
            println!("  not in the atlas: {name}");
            continue;
        };
        let Some((_, rest)) = line.split_once(char::is_whitespace) else { continue };
        let f: Vec<&str> = rest.split(',').map(str::trim).collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok());
        let (Some(atlas), Some(x), Some(y), Some(w), Some(h)) = (f.first(), num(3), num(4), num(6), num(7)) else { continue };
        let bytes = match given {
            Some(b) => b.to_vec(),
            None => match vfs.read(&format!("textures\\interface\\{}", atlas.to_ascii_lowercase())) {
                Some(Ok(b)) => b,
                _ => {
                    println!("  missing atlas: {atlas}");
                    continue;
                }
            },
        };
        let Ok(hd) = fnv_dds::DdsHeader::parse(&bytes) else { continue };
        let Ok(format) = hd.format() else { continue };
        let (aw, ah) = hd.level_dims(0);
        let Some(src) = bytes.get(hd.data_offset()..hd.data_offset() + format.level_size(aw, ah)) else { continue };
        let rgba = match format.block_bytes() {
            Some(_) => fnv_dds::decode_blocks(format, aw, ah, src),
            None => fnv_dds::to_rgba8(format, src),
        };
        let Some(rgba) = rgba else { continue };
        let (px, py) = ((x * aw as f32).round() as u32, (y * ah as f32).round() as u32);
        let (pw, ph) = ((w * aw as f32).round() as u32, (h * ah as f32).round() as u32);
        let (pw, ph) = (pw.min(aw.saturating_sub(px)), ph.min(ah.saturating_sub(py)));
        let k = shrink.max(1);
        let (ow, oh) = (pw / k, ph / k);
        let mut out_bytes = Vec::with_capacity(8 + (ow * oh * 4) as usize);
        out_bytes.extend_from_slice(&ow.to_le_bytes());
        out_bytes.extend_from_slice(&oh.to_le_bytes());
        for oy in 0..oh {
            for ox in 0..ow {
                let mut sum = [0u32; 4];
                for dy in 0..k {
                    for dx in 0..k {
                        let s = (((py + oy * k + dy) * aw + px + ox * k + dx) * 4) as usize;
                        for (c, v) in sum.iter_mut().enumerate() {
                            *v += u32::from(rgba[s + c]);
                        }
                    }
                }
                out_bytes.extend(sum.iter().map(|v| (v / (k * k)) as u8));
            }
        }
        let (pw, ph) = (ow, oh);
        std::fs::write(dir.join(format!("{out}.rgba")), &out_bytes).expect("atlas piece");
        println!("  {name}: {pw} x {ph} from {atlas}");
        written += 1;
    }
    written
}

/// A DXT picture's size and blocks at mip level `level`, the colours alone (DXT1, 8 bytes a
/// block; DXT3 and DXT5 lose their alpha, their blocks put in DXT1's four-colour order).
fn colour_blocks(bytes: &[u8], level: u32) -> Option<(usize, usize, Vec<[u8; 8]>)> {
    let h = fnv_dds::DdsHeader::parse(bytes).ok()?;
    let f = h.format().ok()?;
    if level >= h.levels() {
        return None;
    }
    let size = f.block_bytes()?;
    if !matches!(bytes.get(84..88)?, b"DXT1" | b"DXT3" | b"DXT5") {
        return None;
    }
    let mut at = h.data_offset();
    for l in 0..level {
        let (w, hh) = h.level_dims(l);
        at += f.level_size(w, hh);
    }
    let (w, hh) = h.level_dims(level);
    let data = bytes.get(at..at + f.level_size(w, hh))?;
    let blocks = data
        .chunks_exact(size)
        .map(|b| {
            let mut c: [u8; 8] = b[size - 8..].try_into().unwrap();
            let (a, z) = (u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([c[2], c[3]]));
            if size == 16 && a < z {
                // Four colours always there; here only when the first end is the greater:
                // the ends swapped, each texel's number turned with them (0-1, 2-3).
                c = [c[2], c[3], c[0], c[1], c[4] ^ 0x55, c[5] ^ 0x55, c[6] ^ 0x55, c[7] ^ 0x55];
            }
            c
        })
        .collect();
    Some((w.div_ceil(4) as usize, hh.div_ceil(4) as usize, blocks))
}

/// A DXT1 file without mip levels from its blocks (`bw` across).
fn dxt1_file(bw: usize, blocks: &[[u8; 8]]) -> Vec<u8> {
    let (w, h) = (bw as u32 * 4, (blocks.len() / bw) as u32 * 4);
    let mut out = vec![0u8; 128];
    let mut put = |at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, u32::from_le_bytes(*b"DDS "));
    put(4, 124);
    put(8, 0x0008_1007);
    put(12, h);
    put(16, w);
    put(20, blocks.len() as u32 * 8);
    put(28, 1);
    put(76, 32);
    put(80, 4);
    put(84, u32::from_le_bytes(*b"DXT1"));
    put(108, 0x1000);
    for b in blocks {
        out.extend_from_slice(b);
    }
    out
}

/// The table games' pictures ([`nvv_game::tables`]) into `dir`, their blocks as they are (no
/// new compression): the sheet of the cards with jokers and backs (64 x 128 a card), the
/// reels' symbols, the felts, the Caravan table's boards, the slot machine's front.
fn cook_tables(vfs: &fnv_vfs::Vfs, dir: &std::path::Path) -> usize {
    use nvv_game::tables::{BACK, JOKER, SHEET_COLS, SHEET_ROWS};
    std::fs::create_dir_all(dir).expect("ui/tables");
    let read = |p: &str, level: u32| match vfs.read(p) {
        Some(Ok(b)) => colour_blocks(&b, level),
        _ => None,
    };
    let mut made = 0;
    // A sheet of equal cells, each from a file of its own.
    let mut sheet = |name: &str, cols: usize, rows: usize, (cw, ch): (usize, usize), cells: &[(usize, String, u32)]| {
        let mut out = vec![[0u8; 8]; cols * cw * rows * ch];
        for (cell, path, level) in cells {
            match read(path, *level) {
                Some((w, h, b)) if (w, h) == (cw, ch) => {
                    let (x0, y0) = (cell % cols * cw, cell / cols * ch);
                    for y in 0..ch {
                        let at = (y0 + y) * cols * cw + x0;
                        out[at..at + cw].copy_from_slice(&b[y * cw..(y + 1) * cw]);
                    }
                }
                _ => println!("  missing: {path}"),
            }
        }
        std::fs::write(dir.join(name), dxt1_file(cols * cw, &out)).expect("table sheet");
        made += 1;
    };
    let deck = r"textures\terminals\nv_playingcards";
    let mut cards: Vec<(usize, String, u32)> = Vec::new();
    for (s, suit) in ["c", "d", "h", "s"].iter().enumerate() {
        cards.extend((1..=13).map(|r| (nvv_game::tables::card_cell(s, r), format!(r"{deck}\deckc\cardc_{suit}{r:02}.dds"), 1)));
    }
    cards.extend([(JOKER, "deckc\\cardc_j01"), (JOKER + 1, "deckc\\cardc_j02"), (BACK, "deckc\\cardc_back1"), (BACK + 1, "deckg\\cardg_back"), (BACK + 2, "deckt\\cardt_back"), (BACK + 3, "decku\\cardu_back")].map(|(k, n)| (k, format!(r"{deck}\{n}.dds"), 1)));
    sheet("cards.dds", SHEET_COLS, SHEET_ROWS, (16, 32), &cards);
    // Bell, BAR, Seven, Lemon, Grapes, Orange, Cherry: the rules' order.
    let symbols: Vec<(usize, String, u32)> = [1, 2, 3, 4, 6, 7, 5].iter().enumerate().map(|(k, n)| (k, format!(r"textures\terminals\nv_slotmachine\nv_slotmachine-symbol{n}.dds"), 0)).collect();
    sheet("symbols.dds", 4, 2, (64, 32), &symbols);
    // Whole pictures or their upper rows: (file, level, the share of the height kept).
    for (name, path, level, keep) in [
        ("roulette.dds", r"textures\terminals\nv_roulette\nv_roulette02.dds", 0, 2),
        ("baize.dds", r"textures\terminals\nv_blackjack\nv_blackjack-table02.dds", 1, 1),
        ("blackjack.dds", r"textures\terminals\nv_blackjack\nv_blackjack-table03.dds", 1, 1),
        ("boards.dds", r"textures\terminals\nv_caravan\nv_caravan-table01.dds", 1, 1),
        ("slot.dds", r"textures\terminals\nv_slotmachine\nv_slotmachine-minigame01.dds", 0, 1),
    ] {
        match read(path, level) {
            Some((w, h, b)) => {
                std::fs::write(dir.join(name), dxt1_file(w, &b[..w * (h / keep)])).expect("table picture");
                made += 1;
            }
            None => println!("  missing: {path}"),
        }
    }
    made
}

fn cook_credits(data: &std::path::Path, out: &std::path::Path, vfs: &fnv_vfs::Vfs) -> std::io::Result<()> {
    let text = fnv_util::text::decode(&std::fs::read(data.join("Credits.txt"))?);
    std::fs::create_dir_all(out)?;
    std::fs::write(out.join("credits.txt"), text)?;
    let mut pictures = 0;
    for name in ["falloutlogo.dds", "thirdpartylogos.dds"] {
        if let Some(Ok(bytes)) = vfs.read(&format!("textures\\interface\\credits\\{name}")) {
            std::fs::write(out.join(name), bytes)?;
            pictures += 1;
        }
    }
    println!("Credits: {pictures} pictures and credits.txt in {}", out.display());
    Ok(())
}

/// The HUD's pictures out of the archives into `<cooked>/ui/hud/`.
fn cook_hud(cooked: &str, vfs: &fnv_vfs::Vfs) {
    let hud = std::path::PathBuf::from(cooked).join("ui").join("hud");
    std::fs::create_dir_all(&hud).expect("ui/hud");
    let mut pictures = 0;
    for (src, name) in [
        ("textures\\interface\\hud\\glow_hud_left_seperatorglow.dds", "left_bracket.dds"),
        ("textures\\interface\\hud\\glow_hud_right_seperatorglow.dds", "right_bracket.dds"),
        ("textures\\interface\\hud\\hud_tick_mark.dds", "tick.dds"),
        ("textures\\interface\\hud\\glow_hud_comp_direction_strip.dds", "compass.dds"),
        ("textures\\interface\\shared\\arrow\\repair_meter_pips.dds", "cnd_arrows.dds"),
        ("textures\\interface\\hud\\glow_crosshair.dds", "crosshair.dds"),
        ("textures\\interface\\pause\\pausescreen01.dds", "pause.dds"),
        ("textures\\interface\\wait\\wait_meter.dds", "wait_meter.dds"),
        ("textures\\interface\\wait\\wait_pointer.dds", "wait_pointer.dds"),
        // The shields of armour that holds: plain, and against armour-piercing.
        ("textures\\interface\\hud\\hud_icon_armor.dds", "armor.dds"),
        ("textures\\interface\\hud\\hud_icon_armor_ap.dds", "armor_ap.dds"),
        // The container, barter and quantity menus' pictures (NVForever barter-menu.md §1,
        // §7): the headings' and the meter's arrows, the caps flow's two arrows, the item
        // arrow between the container menu's halves.
        ("textures\\interface\\main\\main_arrow_left.dds", "arrow_left.dds"),
        ("textures\\interface\\main\\main_arrow_right.dds", "arrow_right.dds"),
        ("textures\\interface\\barter\\barter_arrow_buy.dds", "caps_buy.dds"),
        ("textures\\interface\\barter\\barter_arrow_sell.dds", "caps_sell.dds"),
        ("textures\\interface\\shared\\arrow\\left.dds", "item_left.dds"),
        ("textures\\interface\\shared\\arrow\\right.dds", "item_right.dds"),
        // The compass's marks and the enemy's health bracket (NVForever hud.md §8, §11): an
        // actor's tick, a place not yet found and one found, the quest target, the player's
        // own marker, the bracket under the enemy's ticks.
        ("textures\\interface\\hud\\glow_hud_tick_mark.dds", "compass_tick.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_landmark.dds", "compass_landmark.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_landmark_discovered.dds", "compass_found.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_objective_marker.dds", "compass_quest.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_pc_marker.dds", "compass_player.dds"),
        ("textures\\interface\\hud\\glow_enemy_health_seperator.dds", "enemy_bracket.dds"),
        // V.A.T.S.'s pictures (menus\vats_menu.xml): a body part's bracket by its side
        // (right, left, chest, head) and its shadow, the queue's divider.
        ("textures\\interface\\vats\\vats_right_divider.dds", "vats_right.dds"),
        ("textures\\interface\\vats\\vats_left_divider.dds", "vats_left.dds"),
        ("textures\\interface\\vats\\vats_chest_divider.dds", "vats_chest.dds"),
        ("textures\\interface\\vats\\vats_head_divider.dds", "vats_head.dds"),
        ("textures\\interface\\vats\\vats_right_divider_shadow.dds", "vats_right_shadow.dds"),
        ("textures\\interface\\vats\\vats_left_divider_shadow.dds", "vats_left_shadow.dds"),
        ("textures\\interface\\vats\\vats_chest_divider_shadow.dds", "vats_chest_shadow.dds"),
        ("textures\\interface\\vats\\vats_head_divider_shadow.dds", "vats_head_shadow.dds"),
        ("textures\\interface\\vats\\glow_vats_queue_divider.dds", "vats_queue.dds"),
        ("textures\\interface\\barter\\barter_arrow_sell_on.dds", "caps_sell_on.dds"),
        ("textures\\interface\\barter\\barter_arrow_buy_on.dds", "caps_buy_on.dds"),
        // The radiation meter (NVForever radiation.md §6): its bracket and pointer.
        ("textures\\interface\\hud\\glow_messages_radiation_seperator_right.dds", "rad_bracket.dds"),
        ("textures\\interface\\hud\\glow_messages_radiation_seperator_arrow.dds", "rad_pointer.dds"),
        // The XP meter (NVForever xp_meter.rs, experience.md §4): its bracket and pointer.
        ("textures\\interface\\hud\\glow_xp_bar_over.dds", "xp_bracket.dds"),
        ("textures\\interface\\hud\\glow_xp_bar_pointer.dds", "xp_pointer.dds"),
        // The grenade indicator (NVForever grenade_indicator.rs, hud.md §15).
        ("textures\\interface\\hud\\explosive_indicator.dds", "grenade.dds"),
    ] {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(hud.join(name), &bytes).expect("hud picture");
                pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("HUD, pause, wait, item menu, compass V.A.T.S. and radiation, XP and grenade pictures: {pictures} of 39");
}

/// The maps' pictures into `<cooked>/ui/map/`.
fn cook_map(cooked: &str, vfs: &fnv_vfs::Vfs) {
    let map = std::path::PathBuf::from(cooked).join("ui").join("map");
    std::fs::create_dir_all(&map).expect("ui/map");
    let kinds = ["undiscovered", "city", "settlement", "encampment", "natural_landmark", "cave", "factory", "monument", "military", "office", "ruins_town", "ruins_urban", "ruins_sewer", "metro", "vault"];
    let mut map_pictures = 0;
    let mut wanted = Vec::new();
    for (k, kind) in kinds.iter().enumerate() {
        wanted.push((format!("textures\\interface\\icons\\world map\\icon_map_{kind}.dds"), format!("icon_{k}.dds")));
        wanted.push((format!("textures\\interface\\icons\\world map\\inverted\\icon_map_{kind}_inverted.dds"), format!("icon_{k}_inv.dds")));
    }
    wanted.push(("textures\\interface\\icons\\misc\\glow_cursor.dds".into(), "cursor.dds".into()));
    wanted.push(("textures\\interface\\worldmap\\waypoint_node.dds".into(), "node.dds".into()));
    wanted.push(("textures\\interface\\icons\\local map\\icon_local_door.dds".into(), "door.dds".into()));
    for (src, name) in &wanted {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(map.join(name), &bytes).expect("map picture");
                map_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("map pictures: {map_pictures} of {}", wanted.len());
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: nvv-loading <Data dir> <cooked dir> [--menu <schema dir> | --credits-only | --hud-only] <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::PathBuf::from(&args[0]);
    let out = std::path::PathBuf::from(&args[1]).join("ui").join("loading");
    let credits_only = args[2] == "--credits-only";
    let hud_only = args[2] == "--hud-only";
    let (menu_schema, rest) = match args.get(2).map(|s| s.as_str()) {
        Some("--menu") => (args.get(3).cloned(), &args[4..]),
        Some("--credits-only" | "--hud-only") => (None, &args[3..]),
        _ => (None, &args[2..]),
    };
    let names: Vec<&str> = rest.iter().map(|s| s.as_str()).collect();
    let order = fnv_vfs::Vfs::archive_order(&data, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &names);
    let vfs = fnv_vfs::Vfs::open(&data, &order).expect("archives");
    let credits = out.with_file_name("credits");
    if credits_only {
        cook_credits(&data, &credits, &vfs).expect("prepare credits");
        return;
    }
    if data.join("Credits.txt").is_file() {
        cook_credits(&data, &credits, &vfs).expect("prepare credits");
    }
    if hud_only {
        cook_hud(&args[1], &vfs);
        cook_map(&args[1], &vfs);
        return;
    }
    std::fs::create_dir_all(&out).expect("ui/loading");
    let mut screens = 0;
    for i in 1..=30 {
        let path = format!("textures\\interface\\loading\\loading_desktop{i:02}.dds");
        if let Some(Ok(bytes)) = vfs.read(&path) {
            screens += 1;
            std::fs::write(out.join(format!("screen{screens:02}.dds")), &bytes).expect("screen");
        }
    }
    let icon = match vfs.read("textures\\interface\\loading\\glow_loading_vdsgsymbol.dds") {
        Some(Ok(bytes)) => {
            std::fs::write(out.join("icon.dds"), &bytes).expect("icon");
            true
        }
        _ => false,
    };
    // The roulette that turns while the game loads: the loading menu's `loading_pinwheel`
    // (`meshes\interface\circular loading\loading01.nif`) draws these three on its wheel,
    // its ball and the bars at its sides.
    let mut roulette = 0;
    for part in ["wheel", "ball", "bars"] {
        if let Some(Ok(bytes)) = vfs.read(&format!("textures\\interface\\loading\\load_roulette_{part}.dds")) {
            std::fs::write(out.join(format!("roulette_{part}.dds")), &bytes).expect("roulette");
            roulette += 1;
        }
    }
    println!("loading roulette: {roulette} of 3 pictures");
    // The HUD's pictures (NVForever hud.md §2-§4: the brackets, a bar's tick, the compass
    // strip, the condition's arrows, the crosshair), the pause screen (NVForever
    // pause.rs: `pausescreen01.dds`) and the Sleep / Wait menu's slider (wait-menu.md §2:
    // `wait_meter.dds`), into <cooked>/ui/hud/.
    let hud = std::path::PathBuf::from(&args[1]).join("ui").join("hud");
    cook_hud(&args[1], &vfs);
    // The Pip-Boy menu's background and the Status page's Vault Boy, into <cooked>/ui/.
    let mut pip_pictures = 0;
    for (name, src) in nvv_game::pipboy::PICTURES {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(std::path::PathBuf::from(&args[1]).join("ui").join(format!("{name}.dds")), &bytes).expect("Pip-Boy picture");
                pip_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("Pip-Boy pictures: {pip_pictures} of {}", nvv_game::pipboy::PICTURES.len());
    // The Pip-Boy map's pictures (NVForever pipboy.md §5.3): a marker type's icon and its
    // inverted form (under the highlight box), the undiscovered one, the player's arrow and
    // the highlight box's dot, into <cooked>/ui/map/ as `icon_<type>.dds`,
    // `icon_<type>_inv.dds` (type 1 City … 14 Vault, 0 undiscovered), `cursor.dds`,
    // `node.dds`.
    cook_map(&args[1], &vfs);
    // The companion wheel's pictures (NVForever companion-wheel.md §1, §2: the matte, the
    // pie, the eight slices, the commands' icons off and on), into <cooked>/ui/wheel/.
    let wheel = std::path::PathBuf::from(&args[1]).join("ui").join("wheel");
    std::fs::create_dir_all(&wheel).expect("ui/wheel");
    let mut wheel_names: Vec<String> = vec!["hud_comp_bkg".into(), "hud_comp_pie".into()];
    wheel_names.extend((1..=8).map(|k| format!("hud_comp_slice{k}")));
    for icon in ["peaceful", "aggressive", "stimpack", "follow", "stay", "talk", "stepback", "stayclose", "stayfar", "inven", "melee", "ranged"] {
        wheel_names.push(format!("comp_{icon}_off"));
        wheel_names.push(format!("comp_{icon}_on"));
    }
    let mut wheel_pictures = 0;
    for n in &wheel_names {
        match vfs.read(&format!("textures\\interface\\companion_wheel\\{n}.dds")) {
            Some(Ok(bytes)) => {
                std::fs::write(wheel.join(format!("{n}.dds")), &bytes).expect("wheel picture");
                wheel_pictures += 1;
            }
            _ => println!("  missing: companion_wheel/{n}.dds"),
        }
    }
    println!("companion wheel pictures: {wheel_pictures} of {}", wheel_names.len());
    // The hotkeys menu's pictures (nvv_game::hotkeys; documented: `menus\prefabs\hotkeys.xml`,
    // `hotkey.xml`): the compass rose, a key's frame and selection, the type icons, into
    // <cooked>/ui/hotkeys/ (about 0.1 MiB). Without them the menu draws its own frames and
    // the icons' letters.
    let hotkeys = std::path::PathBuf::from(&args[1]).join("ui").join("hotkeys");
    std::fs::create_dir_all(&hotkeys).expect("ui/hotkeys");
    let mut hotkey_wanted: Vec<(String, String)> = ["hot_keys_rose", "hot_keys_box", "hot_keys_selection"]
        .iter()
        .map(|n| (format!(r"textures\interface\hotkeys\{n}.dds"), format!("{n}.dds")))
        .collect();
    for icon in nvv_game::hotkeys::Icon::ALL {
        if let Some(f) = icon.file() {
            hotkey_wanted.push((format!(r"textures\interface\icons\typeicons\hot_keys_icon_{f}.dds"), format!("hot_keys_icon_{f}.dds")));
        }
    }
    let mut hotkey_pictures = 0;
    for (src, name) in &hotkey_wanted {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(hotkeys.join(name), &bytes).expect("hotkeys picture");
                hotkey_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("hotkeys menu pictures: {hotkey_pictures} of {}", hotkey_wanted.len());
    let tables = cook_tables(&vfs, &std::path::PathBuf::from(&args[1]).join("ui").join("tables"));
    println!("table games' pictures: {tables} of 7");
    // The corner messages' bracket and default icon, pieces of the interface's shared atlas
    // (NVForever corner-messages.md §2.1, §2.2, §5), cut out as `<name>.rgba` (width and
    // height, little-endian u32s, then the RGBA texels).
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_messages_seperator_left.dds", "message_bracket"), ("glow_message_vaultboy_neutral.dds", "message_icon"), ("glow_message_vaultboy_very_happy.dds", "message_glad"), ("glow_message_vaultboy_sad.dds", "message_sad"), ("glow_message_vaultboy_in_pain.dds", "message_pain"), ("glow_message_radio_tower.dds", "message_radio"), ("glow_karma_saintly.dds", "karma_saintly"), ("glow_karma_good.dds", "karma_good"), ("glow_karma_bad.dds", "karma_bad"), ("glow_karma_evil.dds", "karma_evil")]);
    println!("corner message pictures: {cut} of 10");
    // The crosshair over something to use: the same arrows in a box open at the top and
    // bottom, `[> <]` (NVForever reticle.md §2-§3), a piece of the same atlas.
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_crosshair_filled.dds", "crosshair_filled")]);
    println!("filled crosshair: {cut} of 1");
    // The line over an item's weight and value in the prompt (NVForever reticle.md §3).
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_hud_bottom_info_seperator_divider.dds", "info_divider")]);
    println!("item figures' line: {cut} of 1");
    // A place not yet found: not loose in the archives, a piece of the shared atlas.
    if !hud.join("compass_landmark.dds").exists() {
        let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_hud_compass_landmark.dds", "compass_landmark")]);
        println!("compass landmark from the atlas: {cut} of 1");
    }
    // The terminals' hacking game takes its words from the game's own list.
    match vfs.read("menus\\falloutdict.txt") {
        Some(Ok(bytes)) => {
            std::fs::write(out.parent().expect("ui").join("falloutdict.txt"), &bytes).expect("falloutdict");
            println!("hacking words: {} bytes", bytes.len());
        }
        _ => println!("hacking words: menus\\falloutdict.txt not found"),
    }
    // The loading screens' texts (LSCR DESC), the last definition of each winning.
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let mut tips: std::collections::BTreeMap<u32, String> = Default::default();
    for (pi, p) in lo.plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            if &r.header.sig != b"LSCR" {
                return;
            }
            let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
            let Ok(subs) = r.subrecords() else { return };
            let text = subs.iter().find(|s| &s.sig == b"DESC").map(|s| nvv_cooked::text::decode_z(&s.data).split_whitespace().collect::<Vec<_>>().join(" "));
            match text.filter(|t| !t.is_empty()) {
                Some(t) => {
                    tips.insert(id, t);
                }
                None => {
                    tips.remove(&id);
                }
            }
        });
    }
    let text: String = tips.values().map(|t| format!("{t}\n")).collect();
    std::fs::write(out.join("tips.txt"), &text).expect("tips.txt");
    cook_icons(&vfs, &lo, &out.parent().expect("ui").join("icons"));
    println!("loading screens: {screens} pictures, icon {icon}, {} texts", tips.len());
    if let Some(schema_dir) = menu_schema {
        let schema = fnv_esm::Schema::load_dir(std::path::Path::new(&schema_dir)).expect("schema");
        let menu = out.parent().expect("ui").join("menu");
        std::fs::create_dir_all(&menu).expect("ui/menu");
        let all = fnv_world::loadscreen::load_screens(&lo, &schema);
        let pictures = fnv_world::loadscreen::main_menu_pictures(&all);
        println!("main menu: {} loading screens flagged Displays In Main Menu of {}", all.iter().filter(|s| s.main_menu).count(), all.len());
        let mut slides = 0;
        for p in &pictures {
            let p = p.to_ascii_lowercase().replace('/', "\\");
            let path = format!("textures\\{}", p.trim_start_matches("textures\\"));
            match vfs.read(&path) {
                Some(Ok(bytes)) => {
                    slides += 1;
                    std::fs::write(menu.join(format!("slide{slides:02}.dds")), &bytes).expect("slide");
                    println!("  slide{slides:02}: {path} ({} bytes)", bytes.len());
                }
                _ => println!("  missing: {path}"),
            }
        }
        let title = match vfs.read("textures\\interface\\main\\main_title.dds") {
            Some(Ok(b)) => std::fs::write(menu.join("title.dds"), b).is_ok(),
            _ => false,
        };
        let theme = match vfs.read("music\\special\\maintitle.mp3") {
            Some(Ok(b)) => Some(b),
            _ => std::fs::read(data.join("Music").join("Special").join("MainTitle.mp3")).ok(),
        };
        let theme = theme.is_some_and(|b| std::fs::write(menu.join("theme.mp3"), b).is_ok());
        println!("main menu: {slides} pictures, title {title}, theme {theme}");
    }
}
