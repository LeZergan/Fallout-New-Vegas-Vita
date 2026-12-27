//! The original's HUD, pause menu and Sleep / Wait menu as the Vita draws them, from the
//! game's own pictures (`nvv-loading` cooks them to `ui/hud/`) and the places NVForever
//! measured on the original (docs/spec-notes/hud.md §2-§4, wait-menu.md §2,
//! engine/nvf-play/src/pause.rs and start_menu.rs).
//!
//! Lengths are the interface's units (the view 960 high) times [`UNIT`]; the Vita's view
//! is 960 × 544 pixels, so 1694 units wide.
//!
//! - **The HUD**: the left bracket (`glow_hud_left_seperatorglow.dds`) 40 units from the
//!   left and 30 from the bottom with "HP" over the health bar and the compass strip
//!   under it; the right bracket mirrored at the right with "AP" over the action points'
//!   bar, and under its line "CND", the weapon's condition and the ammunition. A bar is
//!   37 ticks (`hud_tick_mark.dds`) of 8 units, lit `floor(value × 37)`, at brightness 175;
//!   health empties from the right, action points from the left.
//! - **The pause menu**: the start menu's column at the right (font 7, the highlight box
//!   round the chosen entry) over the pause screen picture (`pausescreen01.dds`, the half
//!   picture at the left and mirrored at the right, at 0.82) over the darkened world.
//! - **The Sleep / Wait menu**: a box 860 × 400 units in the middle, a line along its top
//!   and bottom with short fading uprights at the corners, the question, the slider
//!   (`wait_meter.dds`) with its marker over the hours, the hours line, the date line,
//!   the two buttons at the right.

use crate::mainmenu::UNIT;
use nvv_render::ui::{Align, Ui, AMBER};
use nvv_render::Renderer;
use std::path::Path;

/// The view's width in interface units.
const VIEW_W: f32 = 960.0 / UNIT;
/// The pieces' distance from the view's sides and bottom [NVForever hud.md §4].
const SIDE: f32 = 40.0;
const BOTTOM: f32 = 30.0;
/// The right piece's size [documented: hud_main_menu.xml `ActionPoints`].
const RIGHT_W: f32 = 386.0;
const PIECE_H: f32 = 127.0;
/// The right bracket stands 4 units right of its piece's corner [NVForever hud.md §4].
const RIGHT_BRACKET_X: f32 = 4.0;
/// A bar: 37 ticks of 8 units, 6 wide, 20 high, standing 4 above the long line (y 66)
/// [NVForever hud.md §4].
const TICKS: usize = 37;
const TICK_STEP: f32 = 8.0;
const TICK_W: f32 = 6.0;
const TICK_H: f32 = 20.0;
const BAR_TOP: f32 = 42.0;
/// The bars' start: x 20 on the left, 68 on the right [NVForever hud.md §4].
const HP_X: f32 = 20.0;
const AP_X: f32 = 68.0;
/// The ticks' and the condition bar's brightness, of 255 [NVForever hud.md §4, §14.9].
const BAR_BRIGHT: f32 = 175.0 / 255.0;
/// The compass window: 345 × 64 at (20, 65) of the left piece; the heading at x 154 of
/// it; its right end fading from 273 to 341 [NVForever hud.md §4].
const COMPASS_X: f32 = 20.0;
const COMPASS_Y: f32 = 65.0;
const COMPASS_W: f32 = 345.0;
const COMPASS_H: f32 = 64.0;
const COMPASS_HEADING: f32 = 154.0;
const COMPASS_FADE: (f32, f32) = (273.0, 341.0);
/// The pause screen: its alpha and how much of it lies past the view's edges (its outer
/// side, top, bottom) [NVForever pause.rs SCREEN_ALPHA, SCREEN_CROP_*].
const PAUSE_ALPHA: f32 = 0.82;
const PAUSE_CROP: (f32, f32, f32) = (0.147, 0.051, 0.088);
/// The start menu's column [documented: start_menu.xml, NVForever start_menu.rs].
const ITEM: f32 = 48.0;
const COLUMN: f32 = 375.0;
const RIGHT: f32 = 50.0;
const FONT: u32 = 7;

/// The cooked pictures (`ui/hud/`), uploaded.
#[derive(Default)]
pub struct HudArt {
    left: Option<usize>,
    right: Option<usize>,
    pub(crate) tick: Option<usize>,
    compass: Option<usize>,
    arrows: Option<usize>,
    pub crosshair: Option<usize>,
    /// The crosshair over something the player can use (`[> <]`), from the atlas.
    pub crosshair_filled: Option<usize>,
    /// The double line with a stem over an item's weight and value in the prompt.
    info_divider: Option<usize>,
    pause: Option<usize>,
    wait_meter: Option<usize>,
    wait_pointer: Option<usize>,
    /// The shield of armour that stops a blow.
    armor: Option<usize>,
    /// The container, barter and quantity menus' pictures: the headings' arrows, the caps
    /// flow's arrows (to the merchant, to the player), the item arrows.
    pub(crate) arrow_left: Option<usize>,
    pub(crate) arrow_right: Option<usize>,
    pub caps_buy: Option<usize>,
    pub caps_sell: Option<usize>,
    pub(crate) item_left: Option<usize>,
    pub(crate) item_right: Option<usize>,
    /// The corner messages' bracket and default icon (the shared atlas's pieces).
    message_bracket: Option<usize>,
    message_icon: Option<usize>,
    /// The reputation box's faces: glad, sad (a mixed name gets `message_icon`).
    message_glad: Option<usize>,
    message_sad: Option<usize>,
    /// The corner messages' other pictures ([`Face`]).
    faces: [Option<usize>; 6],
    achievement_icon: Option<usize>,
    /// The compass's marks (an actor's tick, a place not found and found, the quest target,
    /// the player's marker) and the enemy's health bracket.
    compass_tick: Option<usize>,
    compass_landmark: Option<usize>,
    compass_found: Option<usize>,
    compass_quest: Option<usize>,
    compass_player: Option<usize>,
    enemy_bracket: Option<usize>,
    scope_mask: Option<usize>,
    /// V.A.T.S.: a part's bracket by its side (right, left, chest, head), their shadows,
    /// the queue's divider, and the target arrows lit (sell, buy).
    pub vats_bracket: [Option<usize>; 4],
    pub vats_shadow: [Option<usize>; 4],
    pub vats_queue: Option<usize>,
    pub caps_sell_on: Option<usize>,
    pub caps_buy_on: Option<usize>,
    /// The radiation meter's bracket and pointer (NVForever radiation.md §6).
    pub rad_bracket: Option<usize>,
    pub rad_pointer: Option<usize>,
    /// The XP meter's bracket and pointer (`crate::xpmeter`).
    pub xp_bracket: Option<usize>,
    pub xp_pointer: Option<usize>,
    /// The breath meter's texture and model (`crate::breathmeter`).
    pub air: Option<(usize, crate::breathmeter::AirModel)>,
    /// The grenade indicator's picture (`crate::grenademark`).
    pub grenade: Option<usize>,
}

impl HudArt {
    /// Reads and uploads `ui/hud/*.dds` under the cooked folder (the missing ones stay
    /// out: the HUD falls back on lines).
    pub fn load(r: &mut Renderer, cooked: &Path) -> HudArt {
        let dir = cooked.join("ui").join("hud");
        let mut load = |name: &str| {
            let bytes = nvv_cooked::files::read(dir.join(name)).ok()?;
            let gl = &r.gl;
            r.textures.load_dds_smooth(gl, &format!("hud_{name}"), &bytes)
        };
        HudArt {
            left: load("left_bracket.dds"),
            right: load("right_bracket.dds"),
            tick: load("tick.dds"),
            compass: load("compass.dds"),
            arrows: load("cnd_arrows.dds"),
            crosshair: load("crosshair.dds"),
            pause: load("pause.dds"),
            wait_meter: load("wait_meter.dds"),
            wait_pointer: load("wait_pointer.dds"),
            armor: load("armor.dds"),
            arrow_left: load("arrow_left.dds"),
            arrow_right: load("arrow_right.dds"),
            caps_buy: load("caps_buy.dds"),
            caps_sell: load("caps_sell.dds"),
            item_left: load("item_left.dds"),
            item_right: load("item_right.dds"),
            compass_tick: load("compass_tick.dds"),
            compass_landmark: load("compass_landmark.dds"),
            compass_found: load("compass_found.dds"),
            compass_quest: load("compass_quest.dds"),
            compass_player: load("compass_player.dds"),
            enemy_bracket: load("enemy_bracket.dds"),
            vats_bracket: [load("vats_right.dds"), load("vats_left.dds"), load("vats_chest.dds"), load("vats_head.dds")],
            vats_shadow: [load("vats_right_shadow.dds"), load("vats_left_shadow.dds"), load("vats_chest_shadow.dds"), load("vats_head_shadow.dds")],
            vats_queue: load("vats_queue.dds"),
            caps_sell_on: load("caps_sell_on.dds"),
            caps_buy_on: load("caps_buy_on.dds"),
            rad_bracket: load("rad_bracket.dds"),
            rad_pointer: load("rad_pointer.dds"),
            xp_bracket: load("xp_bracket.dds"),
            xp_pointer: load("xp_pointer.dds"),
            grenade: load("grenade.dds"),
            air: nvv_cooked::files::read_to_string(dir.join("air_meter.txt")).ok().as_deref().and_then(crate::breathmeter::AirModel::parse).and_then(|m| Some((load("air_meter.dds")?, m))),
            crosshair_filled: load_piece(r, &dir, "crosshair_filled"),
            info_divider: load_piece(r, &dir, "info_divider"),
            message_bracket: load_piece(r, &dir, "message_bracket"),
            message_icon: load_piece(r, &dir, "message_icon"),
            message_glad: load_piece(r, &dir, "message_glad"),
            message_sad: load_piece(r, &dir, "message_sad"),
            faces: ["message_pain", "karma_saintly", "karma_good", "karma_bad", "karma_evil", "message_radio"].map(|n| load_piece(r, &dir, n)),
            achievement_icon: load_achievement_icon(r),
            scope_mask: load_scope_mask(r),
        }
    }

    /// A corner message's picture, the neutral Vault Boy without its own.
    fn face(&self, face: Face) -> Option<usize> {
        match face {
            Face::Neutral => None,
            Face::Glad => self.message_glad,
            Face::Sad => self.message_sad,
            Face::Pain => self.faces[0],
            Face::KarmaSaintly => self.faces[1],
            Face::KarmaGood => self.faces[2],
            Face::KarmaBad => self.faces[3],
            Face::KarmaEvil => self.faces[4],
            Face::Radio => self.faces[5],
        }
        .or(self.message_icon)
    }

    /// The reputation box's face: more fame than infamy, less, or as much.
    pub fn reputation_face(&self, standing: std::cmp::Ordering) -> Option<usize> {
        match standing {
            std::cmp::Ordering::Greater => self.message_glad,
            std::cmp::Ordering::Less => self.message_sad,
            std::cmp::Ordering::Equal => None,
        }
        .or(self.message_icon)
    }

    /// How many of the twenty-two pictures are in.
    pub fn count(&self) -> usize {
        [
            self.left,
            self.right,
            self.tick,
            self.compass,
            self.arrows,
            self.crosshair,
            self.pause,
            self.wait_meter,
            self.arrow_left,
            self.arrow_right,
            self.caps_buy,
            self.caps_sell,
            self.item_left,
            self.item_right,
            self.message_bracket,
            self.message_icon,
            self.compass_tick,
            self.compass_landmark,
            self.compass_found,
            self.compass_quest,
            self.compass_player,
            self.enemy_bracket,
        ]
        .iter()
        .filter(|t| t.is_some())
        .count()
    }
}

/// A piece of the shared atlas `nvv-loading` cut out (`<name>.rgba`: width, height, the
/// RGBA texels), uploaded.
fn load_piece(r: &mut Renderer, dir: &Path, name: &str) -> Option<usize> {
    let bytes = nvv_cooked::files::read(dir.join(format!("{name}.rgba"))).ok()?;
    let w = u32::from_le_bytes(bytes.get(0..4)?.try_into().ok()?);
    let h = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?);
    let texels = bytes.get(8..8 + (w * h * 4) as usize)?;
    let gl = &r.gl;
    r.textures.load_rgba(gl, &format!("hud_{name}"), w, h, texels)
}

/// The corner message area: 25 from the view's left and 55 from its top; its bracket
/// (470 × 192) 20 above it at 0.65 of the colour, the icon (160 × 160) 25 above it, the
/// text (font 7) 130 in, its first line's letters 30 under the area's top, broken at 330,
/// lines 38 apart [observed: NVForever corner-messages.md §4].
const MESSAGE_X: f32 = 25.0;
const MESSAGE_Y: f32 = 55.0;

fn load_achievement_icon(r: &mut Renderer) -> Option<usize> {
    let pixels = [
        "................", "................", "....########....", "....########....",
        ".##############.", ".##.########.##.", ".##.########.##.", "..############..",
        "...##########...", ".....######.....", "......####......", ".......##.......",
        ".......##.......", ".....######.....", "....########....", "................",
    ];
    let rgba: Vec<u8> = pixels.iter().flat_map(|row| row.bytes()).flat_map(|pixel| {
        [255, 255, 255, if pixel == b'#' { 255 } else { 0 }]
    }).collect();
    r.textures.load_rgba(&r.gl, "hud_achievement_icon", 16, 16, &rgba)
}

fn load_scope_mask(r: &mut Renderer) -> Option<usize> {
    const N: u32 = 128;
    let half = (N as f32 - 1.0) * 0.5;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let dx = (x as f32 - half) / half;
            let dy = (y as f32 - half) / half;
            let d = (dx * dx + dy * dy).sqrt();
            let a = if d <= 0.89 {
                0
            } else if d >= 0.94 {
                255
            } else {
                let t = (d - 0.89) / 0.05;
                ((t * t * (3.0 - 2.0 * t)) * 255.0).round() as u8
            };
            rgba.extend_from_slice(&[0, 0, 0, a]);
        }
    }
    r.textures.load_rgba(&r.gl, "hud_scope_mask", N, N, &rgba)
}

/// Draws the circular scope lens mask and mil-dot crosshair overlay for scoped weapons.
pub fn draw_scope(ui: &mut Ui, art: &HudArt, night_vision: bool) {
    let (cx, cy) = (480.0, 272.0);
    let r = 250.0;
    let (x0, y0, d) = (cx - r, cy - r, r * 2.0);
    let black = [0.0, 0.0, 0.0, 1.0];
    // Black matte outside the circular aperture.
    ui.rect(0.0, 0.0, x0, 544.0, black);
    ui.rect(x0 + d, 0.0, 960.0 - (x0 + d), 544.0, black);
    ui.rect(x0, 0.0, d, y0, black);
    ui.rect(x0, y0 + d, d, 544.0 - (y0 + d), black);
    if let Some(mask) = art.scope_mask {
        ui.image(mask, x0, y0, d, d, [0.0, 0.0, 1.0, 1.0], [1.0; 4]);
    }
    let line = if night_vision { [0.03, 0.14, 0.05, 0.9] } else { [0.02, 0.02, 0.02, 0.92] };
    // Fine inner crosshairs.
    ui.rect(x0 + 14.0, cy - 0.5, d - 28.0, 1.0, line);
    ui.rect(cx - 0.5, y0 + 14.0, 1.0, d - 28.0, line);
    // Bold outer duplex posts.
    let inner = 92.0;
    let outer = 236.0;
    ui.rect(cx - outer, cy - 1.5, outer - inner, 3.0, line);
    ui.rect(cx + inner, cy - 1.5, outer - inner, 3.0, line);
    ui.rect(cx - 1.5, cy - outer, 3.0, outer - inner, line);
    ui.rect(cx - 1.5, cy + inner, 3.0, outer - inner, line);
    // Mil-ticks along each semi-axis.
    for step in [24.0, 48.0, 72.0] {
        ui.rect(cx - step - 0.5, cy - 4.0, 1.0, 8.0, line);
        ui.rect(cx + step - 0.5, cy - 4.0, 1.0, 8.0, line);
        ui.rect(cx - 4.0, cy - step - 0.5, 8.0, 1.0, line);
        ui.rect(cx - 4.0, cy + step - 0.5, 8.0, 1.0, line);
    }
}

/// A corner message's picture (HUDMainMenu::ShowMessage @fnv 0x00775380: its emotion's Vault
/// Boy, or the icon the message names).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Face {
    #[default]
    Neutral,
    Glad,
    Sad,
    Pain,
    KarmaSaintly,
    KarmaGood,
    KarmaBad,
    KarmaEvil,
    Radio,
}

impl Face {
    /// The picture an icon's path names, the neutral one for any not kept.
    pub fn of_icon(path: &str) -> Self {
        let file = path.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
        match file.as_str() {
            "glow_message_vaultboy_very_happy.dds" => Self::Glad,
            "glow_message_vaultboy_sad.dds" => Self::Sad,
            "glow_message_vaultboy_in_pain.dds" => Self::Pain,
            "glow_karma_saintly.dds" => Self::KarmaSaintly,
            "glow_karma_good.dds" => Self::KarmaGood,
            "glow_karma_bad.dds" => Self::KarmaBad,
            "glow_karma_evil.dds" => Self::KarmaEvil,
            "glow_message_radio_tower.dds" => Self::Radio,
            _ => Self::Neutral,
        }
    }
}

/// One corner message at `alpha` (it fades in and out over a quarter second). How far a long
/// one reaches past its bracket (in the interface's units), for what stands under it.
pub fn draw_notice(ui: &mut Ui, art: &HudArt, text: &str, face: Face, alpha: f32) -> f32 {
    draw_corner_notice(ui, art, text, face, alpha, false).1
}

/// Draws the achievement in the same corner with its own icon.
pub fn draw_achievement_notice(ui: &mut Ui, art: &HudArt, text: &str, alpha: f32) -> bool {
    draw_corner_notice(ui, art, text, Face::Neutral, alpha, true).0
}

fn draw_corner_notice(ui: &mut Ui, art: &HudArt, text: &str, face: Face, alpha: f32, achievement: bool) -> (bool, f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return (false, 0.0);
    }
    if let Some(t) = art.message_bracket {
        let k = 0.65;
        ui.image(t, px(MESSAGE_X), px(MESSAGE_Y - 20.0), px(470.0), px(192.0), [0.0, 0.0, 1.0, 1.0], [AMBER[0] * k, AMBER[1] * k, AMBER[2] * k, a]);
    }
    let trophy = if achievement { art.achievement_icon } else { None };
    if let Some(t) = trophy {
        ui.image(t, px(MESSAGE_X + 23.0), px(MESSAGE_Y + 4.0), px(86.0), px(86.0), [0.0, 0.0, 1.0, 1.0], [AMBER[0], AMBER[1], AMBER[2], a]);
    } else if let Some(t) = art.face(face) {
        ui.image(t, px(MESSAGE_X), px(MESSAGE_Y - 25.0), px(160.0), px(160.0), [0.0, 0.0, 1.0, 1.0], [AMBER[0], AMBER[1], AMBER[2], a]);
    }
    let lines = crate::dialogue::wrap(ui, FONT, UNIT, px(330.0), text);
    // Font 7's letters stand 24 under its text's top [NVForever fonts.md §3.1].
    let top = px(MESSAGE_Y + 30.0 - 24.0) + px(24.0) - ui.baseline(FONT, UNIT);
    // A long text runs on below the bracket [NVForever corner-messages.md §4]: cut after four
    // lines, a fifth of the Russian copy's messages lost their end.
    for (k, l) in lines.iter().enumerate() {
        ui.text(FONT, px(MESSAGE_X + 130.0), top + px(38.0 * k as f32), UNIT, [AMBER[0], AMBER[1], AMBER[2], a], Align::Left, l);
    }
    (trophy.is_some(), notice_past(lines.len()))
}

/// How far a message of so many lines reaches past the room above the quest lines (five).
fn notice_past(lines: usize) -> f32 {
    38.0 * lines.saturating_sub(5) as f32
}

/// What the HUD shows.
#[derive(Clone, Debug, Default)]
pub struct HudView {
    /// Health and action points, 0..1.
    pub health: f32,
    pub ap: f32,
    /// In V.A.T.S.: the share of the bar the queued attacks will spend (shown past `ap`,
    /// blinking with the target's damage preview).
    pub ap_queued: f32,
    /// The view's heading, degrees clockwise from north.
    pub heading: f32,
    /// The weapon's condition (0..1), its ammunition (in the weapon, carried besides) and
    /// its ammunition's short name; none for a weapon without (melee, unarmed).
    pub condition: Option<f32>,
    pub ammo: Option<(u32, u32)>,
    pub ammo_label: Option<String>,
    /// The player's armour has just stopped a blow.
    pub shielded: bool,
    /// The bars' and the compass's opacity (the HUD fades with menus).
    pub alpha: f32,
    /// What the compass marks.
    pub marks: Vec<CompassMark>,
    /// While sneaking: the word at the top (see [`SneakWord`]).
    pub sneak: Option<SneakWord>,
    /// The enemy's health bar at the bottom, when one shows.
    pub enemy: Option<EnemyBar>,
    /// The words after "HP": H20, FOD, SLP (Hardcore), RAD, LMB, each with its look, none
    /// when it has nothing to say [NVForever hud.md §13].
    pub needs: [Option<NeedLook>; 5],
    /// Seconds, for the flashing words.
    pub time: f32,
    /// While the player takes radiation: the meter's number ("+9", the level after Rad
    /// Resistance) and the player's rads for its pointer [NVForever radiation.md §6].
    pub radiation: Option<(String, f32)>,
}

/// How a need word shows [NVForever hud.md §13: "faded, not faded, red, red flashing"].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedLook {
    Faded,
    Normal,
    Red,
    Flashing,
}

impl NeedLook {
    /// A need's or the radiation's stage `k` of `n` (thresholds rising): counted from the
    /// worst, the last two flash, the third from last is red, the fourth normal, the
    /// rest faded [NVForever hud.md §13: "Minor faded, Advanced normal, Critical red,
    /// Deadly and Fatal flashing … counted from the worst stage"].
    pub fn of_stage(k: usize, n: usize) -> NeedLook {
        match n.saturating_sub(1).saturating_sub(k) {
            0 | 1 => NeedLook::Flashing,
            2 => NeedLook::Red,
            3 => NeedLook::Normal,
            _ => NeedLook::Faded,
        }
    }

    /// The limb word by the crippled limbs: one normal, two red, three or more flashing.
    pub fn of_limbs(crippled: usize) -> Option<NeedLook> {
        match crippled {
            0 => None,
            1 => Some(NeedLook::Normal),
            2 => Some(NeedLook::Red),
            _ => Some(NeedLook::Flashing),
        }
    }
}

/// The need words and where each ends on the HP line [NVForever hud.md §13: "H20, FOD,
/// SLP, RAD, LMB"; their right ends at 145, 186, 226, 266, 308 of 1280 × 720, in the
/// interface's 960-unit height].
const NEED_WORDS: [&str; 5] = ["H2O", "FOD", "SLP", "RAD", "LMB"];
const NEED_RIGHT: [f32; 5] = [193.0, 248.0, 301.0, 355.0, 411.0];

/// A mark on the compass: its bearing (degrees clockwise from north) and what it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompassMark {
    pub bearing: f32,
    pub kind: MarkKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// An actor nearby: red when it would attack the player.
    Actor { hostile: bool },
    /// A map marker: hollow until the player has been there.
    Place { found: bool },
    /// The active quest's target (or the door towards it).
    Quest,
    /// The player's own marker.
    Player,
}

/// The sneak word [the original's four, NVForever hud.md §9: the two calm ones in the HUD's
/// colour, the two warnings in red].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SneakWord {
    Hidden,
    Detected,
    Caution,
    Danger,
}

impl SneakWord {
    pub fn text(self) -> &'static str {
        match self {
            SneakWord::Hidden => "[HIDDEN]",
            SneakWord::Detected => "[DETECTED]",
            SneakWord::Caution => "[CAUTION]",
            SneakWord::Danger => "[DANGER]",
        }
    }

    fn warning(self) -> bool {
        matches!(self, SneakWord::Caution | SneakWord::Danger)
    }
}

/// The enemy's health bar: whose, how much is left (0..1), whether it would attack,
/// and whether its armour stops the player's blows.
#[derive(Clone, Debug, PartialEq)]
pub struct EnemyBar {
    pub name: String,
    pub health: f32,
    pub hostile: bool,
    pub shielded: bool,
    /// Living Anatomy's figures: its health and damage threshold.
    pub anatomy: Option<(f32, f32)>,
    /// In V.A.T.S.: the share of the bar (0..health) the queued attacks would take if they
    /// all hit, flashing at the bar's lit end [the original's damage preview].
    pub preview: f32,
    /// Seconds, for the flashing.
    pub time: f32,
}

/// The HUD's alternative colour (a hostile's bar, the warnings) [documented:
/// `iSystemColorHUDAlt*` 255, 67, 42; NVForever hud.md §8].
pub const HUD_ALT: [f32; 4] = [1.0, 67.0 / 255.0, 42.0 / 255.0, 1.0];

/// The compass's units: 1024 to a turn, as its strip [NVForever hud.md §11].
const COMPASS_UNITS_PER_DEGREE: f32 = 1024.0 / 360.0;

/// Where on the compass window (units from its left) a bearing stands, the heading at
/// [`COMPASS_HEADING`].
pub fn compass_x(bearing: f32, heading: f32) -> f32 {
    let d = (bearing - heading + 540.0).rem_euclid(360.0) - 180.0;
    COMPASS_HEADING + d * COMPASS_UNITS_PER_DEGREE
}

/// Interface units to the Vita's pixels.
fn px(u: f32) -> f32 {
    u * UNIT
}

/// Draws the HUD's two corners.
pub fn draw_hud(ui: &mut Ui, art: &HudArt, v: &HudView) {
    let a = v.alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let amber = |k: f32| [AMBER[0] * k, AMBER[1] * k, AMBER[2] * k, a];
    let bar_col = amber(BAR_BRIGHT);
    let top = 960.0 - BOTTOM - PIECE_H;
    // The player's armour stopped a blow (HUDMainMenu::ShowDDTIcon @fnv 0x0077f420;
    // `DDTIcon` stands at 414, 852: hud.md).
    if let (true, Some(t)) = (v.shielded, art.armor) {
        ui.image(t, px(414.0), px(852.0), px(32.0), px(32.0), [0.0, 0.0, 1.0, 1.0], amber(1.0));
    }
    // The left piece: its bracket, "HP", the health bar, the compass.
    let lx = SIDE;
    match art.left {
        Some(t) => ui.image(t, px(lx), px(top), px(512.0), px(256.0), [0.0, 0.0, 1.0, 1.0], amber(1.0)),
        None => {
            ui.rect(px(lx + 17.0), px(top + 10.0), px(3.0), px(115.0), amber(1.0));
            ui.rect(px(lx + 17.0), px(top + 66.0), px(343.0), px(3.0), amber(1.0));
        }
    }
    ui.text(FONT, px(lx + 23.0), px(top + 6.0), UNIT, amber(1.0), Align::Left, &ui.own("HP"));
    for (k, look) in v.needs.iter().enumerate() {
        let Some(look) = look else { continue };
        let red = |al: f32| [HUD_ALT[0], HUD_ALT[1], HUD_ALT[2], a * al];
        let col = match look {
            NeedLook::Faded => [AMBER[0], AMBER[1], AMBER[2], a * 124.0 / 255.0],
            NeedLook::Normal => amber(1.0),
            NeedLook::Red => red(1.0),
            // From 128/255 to full on a 0.6 s cosine.
            NeedLook::Flashing => red(0.75 + 0.25 * (v.time * std::f32::consts::TAU / 0.6).cos()),
        };
        ui.text(FONT, px(NEED_RIGHT[k]), px(top + 6.0), UNIT, col, Align::Right, &ui.own(NEED_WORDS[k]));
    }
    let lit = (v.health.clamp(0.0, 1.0) * TICKS as f32).floor() as usize;
    draw_ticks(ui, art, px(lx + HP_X), px(top + BAR_TOP), 0..lit, bar_col);
    let (cx, cy) = (px(lx + COMPASS_X), px(top + COMPASS_Y));
    draw_marks(ui, art, cx, cy, v, true);
    draw_compass(ui, art, cx, cy, v.heading, amber(1.0));
    draw_marks(ui, art, cx, cy, v, false);
    if let Some(w) = v.sneak {
        // Centred at the top, its line 51 down the view, font 7 [observed: NVForever hud.md §9].
        let col = if w.warning() { [HUD_ALT[0], HUD_ALT[1], HUD_ALT[2], a] } else { amber(1.0) };
        ui.text(FONT, 480.0, px(51.0) - ui.baseline(FONT, UNIT), UNIT, col, Align::Center, &ui.own(w.text()));
    }
    if let Some(e) = &v.enemy {
        draw_enemy(ui, art, e, a);
    }
    // The right piece: its bracket, "AP", the action points' bar, CND and the ammunition.
    let rx = VIEW_W - SIDE - RIGHT_W;
    match art.right {
        Some(t) => ui.image(t, px(rx + RIGHT_BRACKET_X), px(top), px(512.0), px(256.0), [0.0, 0.0, 1.0, 1.0], amber(1.0)),
        None => {
            ui.rect(px(rx + 369.0), px(top + 10.0), px(3.0), px(115.0), amber(1.0));
            ui.rect(px(rx + 15.0), px(top + 66.0), px(357.0), px(3.0), amber(1.0));
        }
    }
    ui.text(FONT, px(rx + 355.0), px(top + 6.0), UNIT, amber(1.0), Align::Right, &ui.own("AP"));
    let lit = (v.ap.clamp(0.0, 1.0) * TICKS as f32).floor() as usize;
    draw_ticks(ui, art, px(rx + AP_X), px(top + BAR_TOP), (TICKS - lit)..TICKS, bar_col);
    if v.ap_queued > 0.0 {
        // The queued cost: the ticks it spends, blinking at 2 Hz like the damage preview.
        let spent = ((v.ap + v.ap_queued).clamp(0.0, 1.0) * TICKS as f32).ceil() as usize;
        // On the target bar's clock, so both blink together.
        let t = v.enemy.as_ref().map_or(v.time, |e| e.time);
        let blink = 0.35 + 0.65 * (0.5 + 0.5 * (t * std::f32::consts::TAU * 2.0).sin());
        let col = [bar_col[0], bar_col[1], bar_col[2], bar_col[3] * blink];
        draw_ticks(ui, art, px(rx + AP_X), px(top + BAR_TOP), (TICKS - spent)..(TICKS - lit), col);
    }
    if let Some(c) = v.condition {
        // "CND" ending 11 before the bar, the bar over its ground at x 130-190 (17 before
        // the divider at 207), 2 above the line "CND" stands on, the jamming arrows at
        // three quarters [NVForever hud.md §4].
        ui.text(FONT, px(rx + 119.0), px(top + 80.0), UNIT, amber(1.0), Align::Right, &ui.own("CND"));
        let (bx, by, bw, bh) = (px(rx + 130.0), px(top + 84.0), px(60.0), px(20.0));
        ui.rect(bx, by, bw, bh, [AMBER[0] * 100.0 / 255.0, AMBER[1] * 100.0 / 255.0, AMBER[2] * 100.0 / 255.0, a]);
        ui.rect(bx, by, bw * c.clamp(0.0, 1.0), bh, bar_col);
        if let Some(t) = art.arrows {
            let s = px(22.0);
            ui.image(t, bx + bw * 0.75 - s * 0.5, by - px(1.0), s, bh + px(2.0), [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 0.0, a]);
        }
    }
    if let Some((mag, rest)) = v.ammo {
        ui.text(FONT, px(rx + 360.0), px(top + 80.0), UNIT, amber(1.0), Align::Right, &format!("{mag}/{rest}"));
        if let Some(l) = v.ammo_label.as_deref().filter(|l| !l.is_empty()) {
            ui.text(FONT, px(rx + 214.0), px(top + 80.0), UNIT, amber(1.0), Align::Left, l);
        }
    }    if let Some((value, rads)) = &v.radiation {
        draw_radiation(ui, art, value, *rads, a);
    }
}

/// The radiation meter at the top right, in the HUD's alternative colour, the mirror of the
/// corner messages' bracket: the bracket's line 47 under the view's top and its upright 57
/// in from the right edge; the pointer at `15 + 0.3 x rads` under the notches; "+n" and
/// "RAD/SEC" under it against the upright [NVForever radiation.md §6, whose lengths are in
/// pixels at 720 lines: here in interface units, 960 high, times 4/3].
fn draw_radiation(ui: &mut Ui, art: &HudArt, value: &str, rads: f32, a: f32) {
    const S: f32 = 960.0 / 720.0;
    let width = 960.0 / UNIT;
    let col = [HUD_ALT[0], HUD_ALT[1], HUD_ALT[2], a];
    // The piece (367 x 60): its right edge 51.8 in from the view's, its top 32.6 down.
    let (left, top) = (width - (51.8 + 367.0) * S, 32.6 * S);
    let at = |x: f32| px(left + x * S);
    match art.rad_bracket {
        Some(t) => ui.image(t, at(-135.0), px(top), px(512.0 * S), px(128.0 * S), [0.0, 0.0, 1.0, 1.0], col),
        None => {
            ui.rect(at(38.0), px(top + 13.0 * S), px(323.0 * S), px(3.0), col);
            ui.rect(at(360.0), px(top + 13.0 * S), px(3.0), px(80.0 * S), col);
        }
    }
    let x = 15.0 + 0.3 * rads.clamp(0.0, 1000.0);
    match art.rad_pointer {
        Some(t) => ui.image(t, at(x), px(top + 25.0 * S), px(46.0 * S), px(24.0 * S), [0.0, 0.0, 1.0, 1.0], col),
        None => ui.rect(at(x + 20.0), px(top + 25.0 * S), px(6.0 * S), px(12.0 * S), col),
    }
    // Right to left from the upright: the word, then the value 8 before it, on one line
    // 88.9 under the piece's top.
    let base = px(top + 88.9 * S);
    let word_end = at(342.7);
    let ws = UNIT * 0.9;
    let vs = UNIT * 1.35;
    ui.text(FONT, word_end, base - ui.baseline(FONT, ws), ws, col, Align::Right, &ui.own("RAD/SEC"));
    let vx = word_end - ui.measure(FONT, ws, &ui.own("RAD/SEC")) - px(8.0 * S);
    ui.text(FONT, vx, base - ui.baseline(FONT, vs), vs, col, Align::Right, value);
}

/// The compass's marks in its window at (`x`, `y`) pixels: the actors' ticks (`under`: they
/// are drawn under the strip), else the places, the quest targets (held at the band's ends
/// when off it) and the player's marker; each faded as the strip's right end [NVForever
/// hud.md §11: a tick 32 × 32 at the window's top, its bar's middle (texel 8.5) on the
/// bearing; a place at 0.6 of its picture, its middle 46.7 down; a quest target 40 × 50 at
/// y 5].
fn draw_marks(ui: &mut Ui, art: &HudArt, x: f32, y: f32, v: &HudView, under: bool) {
    let a = v.alpha.clamp(0.0, 1.0);
    let (f0, f1) = COMPASS_FADE;
    let fade = |u: f32| if u <= f0 { 1.0 } else { (1.0 - (u - f0) / (f1 - f0)).clamp(0.0, 1.0) };
    let mut order: Vec<&CompassMark> = v.marks.iter().filter(|m| matches!(m.kind, MarkKind::Actor { .. }) == under).collect();
    // Places first, then quest targets, then the player's marker over them.
    order.sort_by_key(|m| match m.kind {
        MarkKind::Actor { .. } => 0,
        MarkKind::Place { .. } => 1,
        MarkKind::Quest => 2,
        MarkKind::Player => 3,
    });
    for m in order {
        let mut u = compass_x(m.bearing, v.heading);
        let pinned = matches!(m.kind, MarkKind::Quest | MarkKind::Player);
        if !(0.0..=COMPASS_W).contains(&u) {
            if !pinned {
                continue;
            }
            // Held at the band's end: the left end's box at 0 [observed: NVForever hud.md
            // §11]; at the right where the strip's fade starts, so it stays seen.
            u = if u < 0.0 { 20.0 } else { f0 };
        }
        let k = fade(u) * a;
        if k <= 0.0 {
            continue;
        }
        let (tex, w, h, top, col) = match m.kind {
            MarkKind::Actor { hostile } => (art.compass_tick, 32.0, 32.0, 0.0, if hostile { HUD_ALT } else { AMBER }),
            MarkKind::Place { found } => (if found { art.compass_found } else { art.compass_landmark }, 38.4, 38.4, 46.7 - 19.2, AMBER),
            MarkKind::Quest => (art.compass_quest, 40.0, 50.0, 5.0, AMBER),
            MarkKind::Player => (art.compass_player, 40.0, 50.0, 5.0, AMBER),
        };
        let left = match m.kind {
            MarkKind::Actor { .. } => u - 8.5,
            _ => u - w * 0.5,
        };
        let c = [col[0], col[1], col[2], k];
        match tex {
            Some(t) => ui.image(t, x + px(left), y + px(top), px(w), px(h), [0.0, 0.0, 1.0, 1.0], c),
            None => ui.rect(x + px(u - 3.0), y + px(top + 4.0), px(6.0), px(h * 0.6), c),
        }
    }
}

/// Only the enemy's name and health of `v`.
pub fn draw_enemy_only(ui: &mut Ui, art: &HudArt, v: &HudView) {
    if let Some(e) = &v.enemy {
        draw_enemy(ui, art, e, v.alpha.clamp(0.0, 1.0));
    }
}

/// The enemy's health: the bracket (500 × 64 at (-7, 3) of a piece 350 × 52 centred across
/// the view, 843 down), 31 ticks standing on its line between its corner marks, lit from
/// the middle (`ceil(health × 31)`, an odd one gone from the right first), the name centred
/// under the line in font 7, its baseline 53 down the piece; red for one that would attack
/// [NVForever hud.md §8].
fn draw_enemy(ui: &mut Ui, art: &HudArt, e: &EnemyBar, a: f32) {
    let col = if e.hostile { HUD_ALT } else { AMBER };
    let c = |k: f32| [col[0] * k, col[1] * k, col[2] * k, a];
    let (x0, y0) = (VIEW_W * 0.5 - 175.0, 843.0);
    match art.enemy_bracket {
        Some(t) => ui.image(t, px(x0 - 7.0), px(y0 + 3.0), px(500.0), px(64.0), [0.0, 0.0, 1.0, 1.0], c(1.0)),
        None => ui.rect(px(x0 + 40.0), px(y0 + 24.0), px(260.0), px(2.0), c(1.0)),
    }
    // The ticks between the corner marks' inner edges (texels 56 and 307 of 512, the
    // picture drawn 500 wide), standing on the line (texel row 21).
    const N: usize = 31;
    let inner = (-7.0 + 56.0 * 500.0 / 512.0, -7.0 + 307.0 * 500.0 / 512.0);
    let start = x0 + (inner.0 + inner.1) * 0.5 - N as f32 * TICK_STEP * 0.5;
    let lit = (e.health.clamp(0.0, 1.0) * N as f32).ceil() as usize;
    let first = (N - lit) / 2;
    // The ticks the queued attacks would take flash (V.A.T.S.'s damage preview); the bar
    // shrinks from both ends, so they are the outer ones of each side.
    let gone = ((e.preview.clamp(0.0, e.health.max(0.0)) * N as f32).round() as usize).min(lit);
    if gone > 0 {
        let (left, right) = (gone / 2 + gone % 2, gone / 2);
        let keep = first + left..first + lit - right;
        draw_ticks(ui, art, px(start), px(y0 + 3.0 + 21.0 - TICK_H), keep, c(BAR_BRIGHT));
        let blink = 0.35 + 0.65 * (0.5 + 0.5 * (e.time * std::f32::consts::TAU * 2.0).sin());
        let flash = [col[0], col[1], col[2], a * blink];
        draw_ticks(ui, art, px(start), px(y0 + 3.0 + 21.0 - TICK_H), first..first + left, flash);
        draw_ticks(ui, art, px(start), px(y0 + 3.0 + 21.0 - TICK_H), first + lit - right..first + lit, flash);
    } else {
        draw_ticks(ui, art, px(start), px(y0 + 3.0 + 21.0 - TICK_H), first..first + lit, c(BAR_BRIGHT));
    }
    if e.shielded {
        // Its armour stops the player's blows (HUDMainMenu::ShowEnemyDDTIcon @fnv 0x0077f490;
        // `DDTIconEnemy` stands 207 left of the view's middle, 846 down: hud.md).
        if let Some(t) = art.armor {
            ui.image(t, 480.0 - px(207.0), px(846.0), px(32.0), px(32.0), [0.0, 0.0, 1.0, 1.0], [HUD_ALT[0], HUD_ALT[1], HUD_ALT[2], a]);
        }
    }
    let mid = x0 + (inner.0 + inner.1) * 0.5;
    ui.text(FONT, px(mid), px(y0 + 53.0) - ui.baseline(FONT, UNIT), UNIT, c(1.0), Align::Center, &e.name);
    if let Some((health, dt)) = e.anatomy {
        let line = format!("{} {:.0}  {} {dt:.1}", ui.string("sHealth"), health.max(0.0), ui.string("sInventoryDamageThreshold"));
        ui.text(FONT, px(mid), px(y0 + 90.0) - ui.baseline(FONT, UNIT), UNIT, c(1.0), Align::Center, &line);
    }
}

/// The prompt under the crosshair: what the player can do with the thing there.
pub struct Prompt {
    /// The action ("Talk"), with the pad's button before it; empty: the name alone.
    pub verb: String,
    pub name: String,
    /// An item's weight and value.
    pub figures: Option<(f32, i32)>,
    /// A line under the name: a lock's level, "[EMPTY]".
    pub note: Option<String>,
    /// Someone else's: in the crime colour.
    pub crime: bool,
}

/// Draws the prompt where the original has it, low on the view: the action's line 326.5
/// units under the view's middle and the name's 40 lower, in font 7, their middles 3 units
/// left and 1 right of the view's, the button ending 11 units before the action; for an
/// item the double line and its weight and value under that [NVForever reticle.md §3:
/// measured on the original's screens, `engine/nvf-play/src/reticle.rs`].
pub fn draw_prompt(ui: &mut Ui, art: &HudArt, p: &Prompt) {
    let col = if p.crime { HUD_ALT } else { AMBER };
    let (cx, cy) = (VIEW_W * 0.5, 480.0);
    let line = |ui: &mut Ui, x: f32, base: f32, align: Align, t: &str| ui.text(FONT, px(x), px(base) - ui.baseline(FONT, UNIT), UNIT, col, align, t);
    let base = cy + 326.5;
    if !p.verb.is_empty() {
        line(ui, cx - 3.0, base, Align::Center, &p.verb);
        let half = ui.measure(FONT, UNIT, &p.verb) / UNIT * 0.5;
        line(ui, cx - 3.0 - half - 11.0, base, Align::Right, "X)");
    }
    line(ui, cx + 1.0, base + 40.0, Align::Center, &p.name);
    if let Some(n) = &p.note {
        line(ui, cx + 1.0, base + 80.0, Align::Center, n);
    }
    if let Some((weight, value)) = p.figures {
        let top = base + 40.0 + 8.5;
        let stem = cx - 4.0;
        if let Some(t) = art.info_divider {
            ui.image(t, px(stem - 160.5), px(top), px(512.0), px(128.0), [0.0, 0.0, 1.0, 1.0], col);
        }
        let (wg, val) = (ui.string("sInventoryWeightUpper").to_string(), ui.string("sInventoryValue").to_string());
        let y = top + 50.5;
        let weight = if weight > 0.0 { figure(weight) } else { "--".to_string() };
        let value = if value > 0 { value.to_string() } else { "--".to_string() };
        line(ui, stem - 145.0, y, Align::Left, &wg);
        line(ui, stem - 21.0, y, Align::Right, &weight);
        line(ui, stem + 9.5, y, Align::Left, &val);
        line(ui, stem + 135.0, y, Align::Right, &value);
    }
}

/// A weight without trailing zeros ("2", "0.5", "0.25").
fn figure(v: f32) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Ticks `which` of a bar starting at (`x`, `y`) pixels.
fn draw_ticks(ui: &mut Ui, art: &HudArt, x: f32, y: f32, which: std::ops::Range<usize>, col: [f32; 4]) {
    for k in which {
        let tx = x + px(k as f32 * TICK_STEP);
        match art.tick {
            // The picture's block: 8 × 20 of its 8 × 32 (the block 6 wide, clear after).
            Some(t) => ui.image(t, tx, y, px(TICK_STEP), px(TICK_H), [0.0, 0.0, 1.0, 20.0 / 32.0], col),
            None => ui.rect(tx, y, px(TICK_W), px(TICK_H), col),
        }
    }
}

/// The compass strip in its window at (`x`, `y`) pixels: the heading at
/// [`COMPASS_HEADING`], the strip (1024 units a turn) wrapping, its right end fading.
fn draw_compass(ui: &mut Ui, art: &HudArt, x: f32, y: f32, heading: f32, col: [f32; 4]) {
    let Some(t) = art.compass else { return };
    let h = if heading.is_finite() { heading.rem_euclid(360.0) } else { 0.0 };
    // The strip's texel at the window's left end.
    let left = (h / 360.0 * 1024.0 - COMPASS_HEADING).rem_euclid(1024.0);
    // The window cut into slices so the right end can fade and the strip can wrap.
    const SLICES: usize = 12;
    let (f0, f1) = COMPASS_FADE;
    let mut u = 0.0;
    while u < COMPASS_W - 0.01 {
        // The slice: to the next of the fade's steps, the strip's wrap or the window's end.
        let fade_step = (f1 - f0) / SLICES as f32;
        let next_fade = if u < f0 { f0 } else { (u + fade_step).min(COMPASS_W) };
        let tex = (left + u).rem_euclid(1024.0);
        let to_wrap = 1024.0 - tex;
        let w = (next_fade - u).min(to_wrap).min(COMPASS_W - u).max(0.01);
        let mid = u + w * 0.5;
        let k = if mid <= f0 { 1.0 } else { (1.0 - (mid - f0) / (f1 - f0)).clamp(0.0, 1.0) };
        if k > 0.0 {
            ui.image(t, x + px(u), y, px(w), px(COMPASS_H), [tex / 1024.0, 0.0, (tex + w) / 1024.0, 1.0], [col[0], col[1], col[2], col[3] * k]);
        }
        u += w;
    }
}

/// The start menu's column at the right (`entries`: the label and whether it can be
/// taken), `sel` chosen with the highlight box while the column has the keys.
pub fn draw_column(ui: &mut Ui, entries: &[(&str, bool)], sel: usize, keys_here: bool) {
    let item = px(ITEM);
    let right = 960.0 - px(RIGHT);
    let width = px(COLUMN);
    let left = right - width;
    let top = (544.0 - item * entries.len() as f32) * 0.5;
    for (i, (label, on)) in entries.iter().enumerate() {
        let y = top + i as f32 * item;
        let chosen = i == sel;
        if chosen && keys_here {
            highlight(ui, left, y, width - px(5.0), item);
        }
        let bright = *on && (keys_here || chosen);
        let col = if bright { AMBER } else { [AMBER[0] * 0.5, AMBER[1] * 0.5, AMBER[2] * 0.5, 0.5] };
        ui.text(FONT, right - px(20.0), y + px(10.0), UNIT, col, Align::Right, &ui.own(label).to_uppercase());
    }
}

/// The highlight box: lines at brightness 200, filled at alpha 40 [documented:
/// list_box.xml `lb_highlight_box`, globals.xml].
pub fn highlight(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
    let line = px(2.0).max(1.5);
    let b = 200.0 / 255.0;
    let lc = [AMBER[0] * b, AMBER[1] * b, AMBER[2] * b, 1.0];
    ui.rect(x, y, w, h, [AMBER[0], AMBER[1], AMBER[2], 40.0 / 255.0]);
    ui.rect(x, y, w, line, lc);
    ui.rect(x, y + h - line, w, line, lc);
    ui.rect(x, y, line, h, lc);
    ui.rect(x + w - line, y, line, h, lc);
}

/// The pause screen over the held world: the world darkened, the picture's half at the
/// left and mirrored at the right.
pub fn draw_pause_screen(ui: &mut Ui, art: &HudArt) {
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.5]);
    let Some(t) = art.pause else { return };
    let (side, top, bottom) = PAUSE_CROP;
    let c = [1.0, 1.0, 1.0, PAUSE_ALPHA];
    ui.image(t, 0.0, 0.0, 480.0, 544.0, [side, top, 1.0, 1.0 - bottom], c);
    ui.image(t, 480.0, 0.0, 480.0, 544.0, [1.0, top, side, 1.0 - bottom], c);
}

/// The Sleep / Wait menu: `question`, the slider at `shown` hours (1..24), the hours
/// line and the date line, the accept word (faint while the hours pass) and the cancel
/// word.
#[allow(clippy::too_many_arguments)]
pub fn draw_wait(ui: &mut Ui, art: &HudArt, question: &str, shown: u32, hours_line: &str, date_line: &str, accept: &str, cancel: &str, passing: bool) {
    let amber = |k: f32| [AMBER[0], AMBER[1], AMBER[2], k];
    // The box: 860 × 400 in the middle, its background dark.
    let (bw, bh) = (px(860.0), px(400.0));
    let (x0, y0) = ((960.0 - bw) * 0.5, (544.0 - bh) * 0.5);
    // [documented: sleep_wait_menu.xml: 940 x 520, 40 and 60 out of it; the buttons end at
    // 838, 265 and 310 down, the time 330 down]
    ui.rect(x0 - px(40.0), y0 - px(60.0), px(940.0), px(520.0), [0.0, 0.0, 0.0, 0.63]);
    let line = px(3.0).max(1.5);
    ui.rect(x0, y0, bw, line, amber(1.0));
    ui.rect(x0, y0 + bh - line, bw, line, amber(1.0));
    // The corners' uprights, 50 high, fading toward the middle of the sides.
    for x in [x0, x0 + bw - line] {
        for k in 0..5 {
            let f = 1.0 - k as f32 / 5.0;
            let h = px(10.0);
            ui.rect(x, y0 + k as f32 * h, line, h, amber(f));
            ui.rect(x, y0 + bh - (k + 1) as f32 * h, line, h, amber(f));
        }
    }
    ui.text(FONT, 480.0, y0 + px(70.0), UNIT, amber(1.0), Align::Center, question);
    // The slider (765 × 95.6 at 50, 165), its marker over the hours.
    let (sw, sh) = (px(765.0), px(95.625));
    let (sx, sy) = (x0 + px(50.0), y0 + px(165.0));
    match art.wait_meter {
        Some(t) => ui.image(t, sx, sy, sw, sh, [0.0, 0.0, 1.0, 1.0], amber(1.0)),
        None => ui.rect(sx, sy + sh * 0.5, sw, px(4.0), amber(1.0)),
    }
    // The picture's 24 ticks lie between its posts (about 5.7% to 92.8% of its width).
    let (p0, p1) = (0.068, 0.926);
    let mx = sx + sw * (p0 + (p1 - p0) * (shown.clamp(1, 24) - 1) as f32 / 23.0);
    match art.wait_pointer {
        Some(t) => ui.image(t, mx - px(24.0), y0 + px(145.0), px(48.0), px(48.0), [0.0, 0.0, 1.0, 1.0], amber(1.0)),
        None => ui.rect(mx - px(8.0), y0 + px(155.0), px(16.0), px(20.0), amber(1.0)),
    }
    ui.text(FONT, 480.0, y0 + px(210.0), UNIT * 1.15, amber(1.0), Align::Center, hours_line);
    ui.text(3, 480.0, y0 + px(330.0), UNIT * 1.4, amber(1.0), Align::Center, date_line);
    // The buttons at the right, one over the other, the key after the word.
    let bx = x0 + px(838.0);
    ui.text(FONT, bx, y0 + px(275.0), UNIT, amber(if passing { 0.45 } else { 1.0 }), Align::Right, &format!("{accept} X)"));
    ui.text(FONT, bx, y0 + px(320.0), UNIT, amber(1.0), Align::Right, &format!("{cancel} O)"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icons_path_names_its_face() {
        assert_eq!(Face::of_icon(r"Interface\Icons\Message Icons\glow_message_vaultboy_in_pain.dds"), Face::Pain);
        assert_eq!(Face::of_icon("interface/icons/Glow_Karma_Evil.DDS"), Face::KarmaEvil);
        assert_eq!(Face::of_icon("something_else.dds"), Face::Neutral);
    }

    #[test]
    fn bearings_stand_on_the_compass_by_its_scale() {
        // Straight ahead at the heading's place; a quarter turn right 256 units on.
        assert!((compass_x(30.0, 30.0) - COMPASS_HEADING).abs() < 1e-3);
        assert!((compass_x(120.0, 30.0) - (COMPASS_HEADING + 256.0)).abs() < 1e-3);
        // Across north: 350 seen from 10 is 20 degrees to the left.
        assert!((compass_x(350.0, 10.0) - (COMPASS_HEADING - 20.0 * 1024.0 / 360.0)).abs() < 1e-3);
    }
}
