//! The pause menu's Settings page: the original's gameplay settings (Difficulty, Hardcore
//! Mode, sights and autosaves), Display, Audio and Controls. Kept in
//! `ux0:data/fnv/settings.txt` (`key value` lines). Hardcore belongs to the saved game.

use crate::detail::{Choice, CHOICES};
use nvv_audio::Volume;

pub const ROWS: &[Row] = &[
    Row::Difficulty, Row::Hardcore, Row::TrueIronSights, Row::SaveOnTravel, Row::SaveOnWait, Row::SaveOnRest, Row::SaveEveryMinute,
    // Test travel: the test builds only.
    #[cfg(feature = "devscript")]
    Row::TestMode,
    Row::Quality, Row::Resolution, Row::SmoothEdges, Row::Objects, Row::Shadows, Row::Glow, Row::AutoDetail,
    Row::Brightness, Row::HudColor, Row::PipColor, Row::PipText, Row::HudOpacity, Row::Crosshair, Row::Subtitles, Row::DialogueSubtitles,
    Row::Volume(Volume::Master), Row::Volume(Volume::Effects), Row::Volume(Volume::Footsteps),
    Row::Volume(Volume::Voice), Row::Volume(Volume::Music), Row::Volume(Volume::Radio),
    Row::Look, Row::InvertY, Row::Gyro, Row::FreeBody, Row::Ds4,
    Row::Bind(0), Row::Bind(1), Row::Bind(2), Row::Bind(3), Row::Bind(4), Row::Bind(5),
];

/// The buttons the Controls page binds (the original's Controls menu binds its actions to
/// keys and buttons; here each of these buttons does what another does): name and pad bit.
/// START, SELECT and the D-pad keep theirs, so that the menus are always in reach.
pub const BINDABLE: [(&str, u32); 6] = [("CROSS", 0x4000), ("CIRCLE", 0x2000), ("SQUARE", 0x8000), ("TRIANGLE", 0x1000), ("L", 0x100), ("R", 0x200)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Group {
    Gameplay,
    Performance,
    Display,
    Audio,
    Controls,
}

impl Group {
    const ALL: [Self; 5] = [Self::Gameplay, Self::Performance, Self::Display, Self::Audio, Self::Controls];
    pub const LABELS: [&'static str; 5] = ["Gameplay", "Speed", "Display", "Audio", "Controls"];

    pub fn first(self) -> usize {
        ROWS.iter().position(|row| row.group() == self).expect("settings group has rows")
    }

    pub fn step(self, by: i32) -> Self {
        Self::ALL[(self as i32 + by).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// The settings' page names in a row `width` wide, from how wide each is at size 1: the size to
/// write them in, and for each where its middle is and where its part of the row ends. Equal
/// parts let "Скорость" run into "Экран" (the Vita, 2026-12-27): the room left over is shared
/// instead, and the size gives way for a gap of [`TAB_GAP`].
pub fn tab_row<const N: usize>(words: [f32; N], width: f32) -> (f32, [(f32, f32); N]) {
    let all = words.iter().sum::<f32>().max(1.0);
    let size = ((width - TAB_GAP * N as f32) / all).min(TAB_SIZE);
    let gap = (width - all * size) / N as f32;
    let mut end = 0.0;
    (size, words.map(|w| {
        let part = w * size + gap;
        end += part;
        (end - part * 0.5, end)
    }))
}

/// The names' size where there is room, and the least space between two [design].
const TAB_SIZE: f32 = 0.84;
const TAB_GAP: f32 = 14.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Difficulty,
    Hardcore,
    TrueIronSights,
    Look,
    InvertY,
    Gyro,
    /// In the third person the body turns the way it walks, and the view goes round it.
    FreeBody,
    /// A DualShock 4 (or 3) through a Bluetooth plugin (ds34vita, ds4vita): its L1/R1,
    /// L3/R3 read, and the pad's ports 0 and 1 both read.
    Ds4,
    /// What button [`BINDABLE`]`[k]` does: another's.
    Bind(u8),
    /// `detail.rs`: what the system the game runs on has room for, or less, or more.
    Quality,
    /// How large the world is drawn, the interface aside: [`RESOLUTIONS`].
    Resolution,
    /// The jagged edges far off are made smooth (`nvv_render`'s `edges`): [`EDGES`].
    SmoothEdges,
    /// How far small objects are drawn: [`OBJECTS`].
    Objects,
    /// People's shadows at once: [`SHADOWS`].
    Shadows,
    /// The glow of bright spots.
    Glow,
    /// What is drawn gives way where frames come late (`quality.rs`).
    AutoDetail,
    Brightness,
    HudColor,
    PipColor,
    /// The size of the names in the Pip-Boy's lists.
    PipText,
    HudOpacity,
    Crosshair,
    Subtitles,
    DialogueSubtitles,
    SaveOnTravel,
    SaveOnWait,
    SaveOnRest,
    SaveEveryMinute,
    /// TRIANGLE in the pause menu: test travel (`teleport.rs`).
    TestMode,
    Volume(Volume),
}

impl Row {
    pub fn group(self) -> Group {
        match self {
            Row::Difficulty | Row::Hardcore | Row::TrueIronSights | Row::SaveOnTravel | Row::SaveOnWait | Row::SaveOnRest | Row::SaveEveryMinute | Row::TestMode => Group::Gameplay,
            Row::Quality | Row::Resolution | Row::SmoothEdges | Row::Objects | Row::Shadows | Row::Glow | Row::AutoDetail => Group::Performance,
            Row::Brightness | Row::HudColor | Row::PipColor | Row::PipText | Row::HudOpacity | Row::Crosshair | Row::Subtitles | Row::DialogueSubtitles => Group::Display,
            Row::Volume(_) => Group::Audio,
            Row::Look | Row::InvertY | Row::Gyro | Row::FreeBody | Row::Ds4 | Row::Bind(_) => Group::Controls,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Row::Difficulty => "Difficulty",
            Row::Hardcore => "Hardcore Mode",
            Row::TrueIronSights => "True Iron Sights",
            Row::Look => "Look Sensitivity",
            Row::InvertY => "Invert Y Axis",
            Row::Gyro => "Gyro Aiming",
            Row::FreeBody => "360 Movement",
            Row::Ds4 => "DualShock 4 Controller",
            Row::Bind(k) => ["CROSS Button", "CIRCLE Button", "SQUARE Button", "TRIANGLE Button", "L Button", "R Button"][k as usize % BINDABLE.len()],
            Row::Quality => "Quality",
            Row::Resolution => "World Resolution",
            Row::SmoothEdges => "Smooth Edges",
            Row::Objects => "Object Distance",
            Row::Shadows => "Shadows",
            Row::Glow => "Glow",
            Row::AutoDetail => "Automatic Detail",
            Row::Brightness => "Brightness",
            Row::HudColor => "HUD Color",
            Row::PipColor => "Pip-Boy Color",
            Row::PipText => "Pip-Boy List Text",
            Row::HudOpacity => "HUD Opacity",
            Row::Crosshair => "Crosshair",
            Row::Subtitles => "General Subtitles",
            Row::DialogueSubtitles => "Dialogue Subtitles",
            Row::SaveOnTravel => "Save on Travel",
            Row::SaveOnWait => "Save on Wait",
            Row::SaveOnRest => "Save on Rest",
            Row::SaveEveryMinute => "Save Every Minute",
            Row::TestMode => "Test Mode",
            Row::Volume(volume) => VOLUMES[volume as usize].1,
        }
    }
}

const VOLUMES: [(&str, &str); Volume::ALL.len()] = [
    ("volume_master", "Master"), ("volume_effects", "Effects"), ("volume_footsteps", "Footsteps"),
    ("volume_voice", "Voice"), ("volume_music", "Music"), ("volume_radio", "Radio"),
];

const BIND_KEYS: [&str; 6] = ["bind_cross", "bind_circle", "bind_square", "bind_triangle", "bind_l", "bind_r"];

/// The sizes of the Pip-Boy's lists: name and share of the full size.
pub const PIP_TEXTS: [(&str, f32); 3] = [("Large", 1.0), ("Medium", 0.8), ("Small", 0.65)];

/// Smooth Edges' choices: about the horizon alone, where edges are the smallest and the most (the user, 2026-12-28:
/// "minimal solution for ladder stuff especially in distance"; the whole picture's took too long).
pub const EDGES: [&str; 2] = ["Off", "On"];
/// World Resolution's choices: name and share of the screen each way; none: what the graphics chip can do
/// ([`crate::share`]).
pub const RESOLUTIONS: [(&str, Option<f32>); 4] = [("Auto", None), ("Full", Some(1.0)), ("90%", Some(0.9)), ("80%", Some(0.8))];
/// How far small objects are drawn: name and share of the usual.
pub const OBJECTS: [(&str, f32); 3] = [("Near", 0.65), ("Normal", 1.0), ("Far", 1.3)];
/// People's shadows at once: name and the most.
pub const SHADOWS: [(&str, usize); 3] = [("Off", 0), ("One", 1), ("Normal", usize::MAX)];

/// The HUD colours to choose from: name and colour (the first is the game's amber).
pub const HUD_COLORS: [(&str, [f32; 3]); 5] = [
    ("Amber", [1.0, 0.71, 0.26]),
    ("Green", [0.10, 1.0, 0.36]),
    ("Blue", [0.30, 0.75, 1.0]),
    ("White", [0.92, 0.92, 0.92]),
    ("Red", [1.0, 0.30, 0.22]),
];

/// The difficulty levels' names [documented: GECK wiki GetGameDifficulty, levels 0-4].
pub const DIFFICULTIES: [&str; 5] = ["Very Easy", "Easy", "Normal", "Hard", "Very Hard"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// 0 Very Easy … 4 Very Hard.
    pub difficulty: u8,
    pub true_iron_sights: bool,
    /// 1 … 10, 5 the view's turn as before.
    pub look: u8,
    pub invert_y: bool,
    pub gyro: bool,
    /// [`Row::FreeBody`]; off by default, as the original.
    pub free_body: bool,
    /// A DualShock 4 through a Bluetooth plugin ([`Row::Ds4`]); off by default.
    pub ds4: bool,
    pub quality: Choice,
    /// Index into [`RESOLUTIONS`].
    pub resolution: u8,
    /// Index into [`EDGES`]. Off by default (the user, 2026-12-27 and 28).
    pub edges: u8,
    /// Index into [`OBJECTS`].
    pub objects: u8,
    /// Index into [`SHADOWS`].
    pub shadows: u8,
    pub glow: bool,
    pub auto_detail: bool,
    /// The picture's brightness, 1 … 10, 5 as cooked [the original's Display page has a
    /// Brightness slider; here one more colour grade after the world's].
    pub brightness: u8,
    /// Index into [`HUD_COLORS`].
    pub hud_color: u8,
    /// Old settings use the HUD color until a separate Pip-Boy color is chosen.
    pub pip_color: Option<u8>,
    /// Index into [`PIP_TEXTS`].
    pub pip_text: u8,
    pub hud_opacity: u8,
    pub crosshair: bool,
    pub subtitles: bool,
    pub dialogue_subtitles: bool,
    pub save_on_travel: bool,
    pub save_on_wait: bool,
    pub save_on_rest: bool,
    pub save_every_minute: bool,
    pub test_mode: bool,
    volumes: [u8; Volume::ALL.len()],
    /// [`Row::Bind`]: button `k` of [`BINDABLE`] does what button `binds[k]` does.
    pub binds: [u8; 6],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            difficulty: 2, true_iron_sights: true, look: 5, invert_y: false, gyro: true, free_body: false, ds4: false, quality: Choice::Auto, resolution: 0, edges: 0, objects: 1, shadows: 2, glow: true, auto_detail: true, brightness: 5, hud_color: 0, pip_color: None, pip_text: 0,
            hud_opacity: 100, crosshair: true, subtitles: true, dialogue_subtitles: true,
            save_on_travel: true, save_on_wait: true, save_on_rest: true, save_every_minute: false, test_mode: false, volumes: [100; Volume::ALL.len()],
            binds: [0, 1, 2, 3, 4, 5],
        }
    }
}

impl Settings {
    /// The pad's buttons as the bindings make them: each bindable button pressed sets the
    /// bit of the one it is bound to.
    pub fn remap(&self, buttons: u32) -> u32 {
        let all = BINDABLE.iter().fold(0, |a, b| a | b.1);
        BINDABLE.iter().zip(self.binds).filter(|((_, bit), _)| buttons & bit != 0).fold(buttons & !all, |a, (_, to)| a | BINDABLE[to as usize % BINDABLE.len()].1)
    }

    /// The right stick's turn rate against the old one (5 is 1).
    pub fn look_scale(&self) -> f32 {
        0.4 + 0.12 * self.look.clamp(1, 10) as f32
    }

    /// The share of the usual distance small objects are drawn to.
    pub fn object_scale(&self) -> f32 {
        OBJECTS[self.objects as usize % OBJECTS.len()].1
    }

    /// The share of the screen the world is drawn at, where one is chosen.
    pub fn world_size(&self) -> Option<f32> {
        RESOLUTIONS[self.resolution as usize % RESOLUTIONS.len()].1
    }

    /// The most shadows of people at once.
    pub fn most_shadows(&self) -> usize {
        SHADOWS[self.shadows as usize % SHADOWS.len()].1
    }

    /// The brightness setting as a multiplier of the picture (5 is 1).
    pub fn brightness_scale(&self) -> f32 {
        0.7 + 0.06 * self.brightness.clamp(1, 10) as f32
    }

    /// The HUD's colour now.
    pub fn hud_rgb(&self) -> [f32; 3] {
        HUD_COLORS[self.hud_color as usize % HUD_COLORS.len()].1
    }

    fn pip_index(&self) -> usize {
        self.pip_color.unwrap_or(self.hud_color) as usize % HUD_COLORS.len()
    }

    pub fn pip_rgb(&self) -> [f32; 3] {
        HUD_COLORS[self.pip_index()].1
    }

    /// The Pip-Boy's list text against its full size.
    pub fn pip_text_scale(&self) -> f32 {
        PIP_TEXTS[self.pip_text as usize % PIP_TEXTS.len()].1
    }

    pub fn apply_audio(&self, mixer: &mut nvv_audio::Mixer) {
        for volume in Volume::ALL {
            mixer.set_volume(volume, self.volumes[volume as usize] as f32 * 0.01);
        }
    }

    /// A row's value as the page writes it (`hardcore` the game's).
    pub fn value(&self, row: Row, hardcore: bool) -> String {
        let on = |b: bool| if b { "On" } else { "Off" }.to_string();
        match row {
            Row::Difficulty => DIFFICULTIES[self.difficulty.min(4) as usize].to_string(),
            Row::Hardcore => on(hardcore),
            Row::TrueIronSights => on(self.true_iron_sights),
            Row::Look => self.look.to_string(),
            Row::InvertY => on(self.invert_y),
            Row::Gyro => on(self.gyro),
            Row::FreeBody => on(self.free_body),
            Row::PipText => PIP_TEXTS[self.pip_text as usize % PIP_TEXTS.len()].0.to_string(),
            Row::Ds4 => on(self.ds4),
            Row::Bind(k) => BINDABLE[self.binds[k as usize % 6] as usize % BINDABLE.len()].0.to_string(),
            Row::Quality => CHOICES[self.quality as usize].0.to_string(),
            Row::Resolution => RESOLUTIONS[self.resolution as usize % RESOLUTIONS.len()].0.to_string(),
            Row::SmoothEdges => EDGES[self.edges as usize % EDGES.len()].to_string(),
            Row::Objects => OBJECTS[self.objects as usize % OBJECTS.len()].0.to_string(),
            Row::Shadows => SHADOWS[self.shadows as usize % SHADOWS.len()].0.to_string(),
            Row::Glow => on(self.glow),
            Row::AutoDetail => on(self.auto_detail),
            Row::Brightness => self.brightness.to_string(),
            Row::HudColor => HUD_COLORS[self.hud_color as usize % HUD_COLORS.len()].0.to_string(),
            Row::PipColor => HUD_COLORS[self.pip_index()].0.to_string(),
            Row::HudOpacity => format!("{}%", self.hud_opacity),
            Row::Crosshair => on(self.crosshair),
            Row::Subtitles => on(self.subtitles),
            Row::DialogueSubtitles => on(self.dialogue_subtitles),
            Row::SaveOnTravel => on(self.save_on_travel),
            Row::SaveOnWait => on(self.save_on_wait),
            Row::SaveOnRest => on(self.save_on_rest),
            Row::SaveEveryMinute => on(self.save_every_minute),
            Row::TestMode => on(self.test_mode),
            Row::Volume(volume) => format!("{}%", self.volumes[volume as usize]),
        }
    }

    /// Steps a row's value by `by` (±1). Hardcore is the caller's (the game holds it).
    pub fn step(&mut self, row: Row, by: i32) {
        let round = |n: u8, of: usize| (i32::from(n) + by).rem_euclid(of as i32) as u8;
        let percentage = |n: u8| (i32::from(n) + 10 * by).clamp(0, 100) as u8;
        match row {
            Row::Difficulty => self.difficulty = (self.difficulty as i32 + by).clamp(0, 4) as u8,
            Row::TrueIronSights => self.true_iron_sights = !self.true_iron_sights,
            Row::Look => self.look = (self.look as i32 + by).clamp(1, 10) as u8,
            Row::InvertY => self.invert_y = !self.invert_y,
            Row::Gyro => self.gyro = !self.gyro,
            Row::FreeBody => self.free_body = !self.free_body,
            Row::PipText => self.pip_text = (self.pip_text as i32 + by).rem_euclid(PIP_TEXTS.len() as i32) as u8,
            Row::Ds4 => self.ds4 = !self.ds4,
            Row::Bind(k) => {
                let b = &mut self.binds[k as usize % 6];
                *b = (*b as i32 + by).rem_euclid(BINDABLE.len() as i32) as u8;
            }
            Row::Quality => self.quality = CHOICES[(self.quality as i32 + by).rem_euclid(CHOICES.len() as i32) as usize].1,
            Row::Resolution => self.resolution = round(self.resolution, RESOLUTIONS.len()),
            Row::SmoothEdges => self.edges = round(self.edges, EDGES.len()),
            Row::Objects => self.objects = round(self.objects, OBJECTS.len()),
            Row::Shadows => self.shadows = round(self.shadows, SHADOWS.len()),
            Row::Glow => self.glow = !self.glow,
            Row::AutoDetail => self.auto_detail = !self.auto_detail,
            Row::Brightness => self.brightness = (self.brightness as i32 + by).clamp(1, 10) as u8,
            Row::HudColor => self.hud_color = (self.hud_color as i32 + by).rem_euclid(HUD_COLORS.len() as i32) as u8,
            Row::PipColor => self.pip_color = Some((self.pip_index() as i32 + by).rem_euclid(HUD_COLORS.len() as i32) as u8),
            Row::HudOpacity => self.hud_opacity = percentage(self.hud_opacity),
            Row::Crosshair => self.crosshair = !self.crosshair,
            Row::Subtitles => self.subtitles = !self.subtitles,
            Row::DialogueSubtitles => self.dialogue_subtitles = !self.dialogue_subtitles,
            Row::SaveOnTravel => self.save_on_travel = !self.save_on_travel,
            Row::SaveOnWait => self.save_on_wait = !self.save_on_wait,
            Row::SaveOnRest => self.save_on_rest = !self.save_on_rest,
            Row::SaveEveryMinute => self.save_every_minute = !self.save_every_minute,
            Row::TestMode => self.test_mode = !self.test_mode,
            Row::Volume(volume) => self.volumes[volume as usize] = percentage(self.volumes[volume as usize]),
            Row::Hardcore => {}
        }
    }

    pub fn write(&self) -> String {
        [
            ("difficulty", self.difficulty),
            ("true_iron_sights", self.true_iron_sights as u8),
            ("look", self.look),
            ("invert_y", self.invert_y as u8),
            ("gyro", self.gyro as u8),
            ("free_body", self.free_body as u8),
            ("pip_text", self.pip_text),
            ("ds4", self.ds4 as u8),
            ("quality", self.quality as u8),
            // (`smooth_edges` was twice the samples, `soft_edges` the whole picture softened and
            // on by default: neither says what is wished for now.)
            ("resolution", self.resolution),
            ("edges", self.edges),
            ("objects", self.objects),
            ("shadows", self.shadows),
            ("glow", self.glow as u8),
            ("auto_detail", self.auto_detail as u8),
            ("brightness", self.brightness),
            ("hud_color", self.hud_color),
            ("pip_color", self.pip_color.unwrap_or(u8::MAX)),
            ("hud_opacity", self.hud_opacity),
            ("crosshair", self.crosshair as u8),
            ("subtitles", self.subtitles as u8),
            ("dialogue_subtitles", self.dialogue_subtitles as u8),
            ("save_on_travel", self.save_on_travel as u8),
            ("save_on_wait", self.save_on_wait as u8),
            ("save_on_rest", self.save_on_rest as u8),
            ("save_every_minute", self.save_every_minute as u8),
            ("test_mode", self.test_mode as u8),
        ]
        .into_iter()
        .chain(VOLUMES.into_iter().zip(self.volumes).map(|((key, _), value)| (key, value)))
        .chain(BIND_KEYS.into_iter().zip(self.binds))
        .map(|(k, v)| format!("{k} {v}"))
        .collect::<Vec<_>>()
        .join("\n")
            + "\n"
    }

    pub fn read(text: &str) -> Settings {
        let mut s = Settings::default();
        for l in text.lines() {
            let mut f = l.split_whitespace();
            let (Some(k), Some(v)) = (f.next(), f.next()) else { continue };
            let n: Option<u8> = v.parse().ok();
            match (k, n) {
                ("difficulty", Some(n)) => s.difficulty = n.min(4),
                ("true_iron_sights", Some(n)) => s.true_iron_sights = n != 0,
                ("look", Some(n)) => s.look = n.clamp(1, 10),
                ("invert_y", Some(n)) => s.invert_y = n != 0,
                ("gyro", Some(n)) => s.gyro = n != 0,
                ("free_body", Some(n)) => s.free_body = n != 0,
                ("pip_text", Some(n)) => s.pip_text = n % PIP_TEXTS.len() as u8,
                ("ds4", Some(n)) => s.ds4 = n != 0,
                ("quality", Some(n)) => s.quality = CHOICES.get(usize::from(n)).map_or(Choice::Auto, |c| c.1),
                ("resolution", Some(n)) if usize::from(n) < RESOLUTIONS.len() => s.resolution = n,
                // (2 was the whole picture.)
                ("edges", Some(n)) if n <= 2 => s.edges = n.min(1),
                ("objects", Some(n)) if usize::from(n) < OBJECTS.len() => s.objects = n,
                ("shadows", Some(n)) if usize::from(n) < SHADOWS.len() => s.shadows = n,
                ("glow", Some(n)) => s.glow = n != 0,
                ("auto_detail", Some(n)) => s.auto_detail = n != 0,
                ("brightness", Some(n)) => s.brightness = n.clamp(1, 10),
                ("hud_color", Some(n)) => s.hud_color = n % HUD_COLORS.len() as u8,
                ("pip_color", Some(n)) => s.pip_color = (usize::from(n) < HUD_COLORS.len()).then_some(n),
                ("hud_opacity", Some(n)) => s.hud_opacity = n.min(100),
                ("crosshair", Some(n)) => s.crosshair = n != 0,
                ("subtitles", Some(n)) => s.subtitles = n != 0,
                ("dialogue_subtitles", Some(n)) => s.dialogue_subtitles = n != 0,
                ("save_on_travel", Some(n)) => s.save_on_travel = n != 0,
                ("save_on_wait", Some(n)) => s.save_on_wait = n != 0,
                ("save_on_rest", Some(n)) => s.save_on_rest = n != 0,
                ("save_every_minute", Some(n)) => s.save_every_minute = n != 0,
                ("test_mode", Some(n)) => s.test_mode = cfg!(feature = "devscript") && n != 0,
                (key, Some(n)) => {
                    if let Some(index) = VOLUMES.iter().position(|(name, _)| *name == key) {
                        s.volumes[index] = n.min(100);
                    } else if let Some(index) = BIND_KEYS.iter().position(|name| *name == key) {
                        s.binds[index] = n % BINDABLE.len() as u8;
                    }
                }
                _ => {}
            }
        }
        s
    }

    pub fn load(path: &std::path::Path) -> Settings {
        std::fs::read_to_string(path).map(|t| Settings::read(&t)).unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(path, self.write())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_a_russian_name() {
        use nvv_cooked::words::{russian, setting};
        for name in ROWS.iter().map(|r| r.label()) {
            assert!(setting(name).is_some() || russian(name).is_some(), "{name}");
        }
    }

    #[test]
    fn the_page_names_never_touch() {
        // The Russian names' widths on the Vita, and short ones.
        for words in [[49.0, 106.0, 64.0, 67.0, 94.0], [20.0, 30.0, 20.0, 30.0, 20.0]] {
            let (size, at) = tab_row(words, 350.0);
            assert!(size > 0.6 && size <= TAB_SIZE);
            let mut last = 0.0;
            for (w, (middle, end)) in words.iter().zip(at) {
                let half = w * size * 0.5;
                assert!(middle - half - last >= TAB_GAP * 0.5 - 0.01 && end - middle - half >= TAB_GAP * 0.5 - 0.01);
                last = end;
            }
            assert!((last - 350.0).abs() < 0.01);
        }
    }

    #[test]
    fn bindings_swap_buttons_and_are_kept() {
        let mut s = Settings::default();
        assert_eq!(s.remap(0x4000 | 0x10 | 0x8), 0x4000 | 0x10 | 0x8, "as they are by default");
        // CROSS does TRIANGLE's, TRIANGLE does CROSS's.
        s.step(Row::Bind(0), 3);
        s.step(Row::Bind(3), -3);
        assert_eq!(s.remap(0x4000), 0x1000);
        assert_eq!(s.remap(0x1000 | 0x8), 0x4000 | 0x8, "START keeps its own");
        assert_eq!(s.remap(0x4000 | 0x1000), 0x4000 | 0x1000);
        assert_eq!(s.value(Row::Bind(0), false), "TRIANGLE");
        let back = Settings::read(&s.write());
        assert_eq!(back.binds, s.binds);
        assert_eq!(Settings::read("").binds, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn periodic_autosave_is_independent_of_travel_wait_and_rest() {
        let mut s = Settings::read("save_on_travel 0\nsave_on_rest 1\nsave_on_wait 1\n");
        assert_eq!(Row::SaveEveryMinute.group(), Group::Gameplay);
        assert!(ROWS.contains(&Row::SaveEveryMinute));
        let before = s.save_every_minute;
        s.step(Row::SaveEveryMinute, 1);
        assert_ne!(before, s.save_every_minute);
        assert!(!s.save_on_travel && s.save_on_wait && s.save_on_rest);
        assert_eq!(Settings::read(&s.write()), s);
    }

    #[test]
    fn settings_round_trip_and_step() {
        let mut s = Settings::default();
        assert_eq!(s.look_scale(), 1.0, "5 turns as before");
        s.step(Row::Difficulty, 1);
        s.step(Row::Difficulty, 5);
        s.step(Row::Look, -9);
        s.step(Row::InvertY, 1);
        s.step(Row::HudColor, -1);
        assert_eq!(s.pip_rgb(), s.hud_rgb(), "legacy setting also colours the Pip-Boy");
        s.step(Row::PipColor, 1);
        s.step(Row::HudOpacity, -2);
        s.step(Row::Crosshair, 1);
        s.step(Row::DialogueSubtitles, -1);
        s.step(Row::SaveOnWait, -1);
        s.step(Row::TrueIronSights, -1);
        s.step(Row::Ds4, 1);
        s.step(Row::Volume(Volume::Music), -3);
        assert_eq!((s.difficulty, s.look, s.invert_y), (4, 1, true));
        assert_eq!(s.value(Row::HudColor, false), "Red");
        assert_eq!(s.value(Row::PipColor, false), "Amber");
        assert_eq!(s.value(Row::HudOpacity, false), "80%");
        assert_eq!(s.value(Row::Volume(Volume::Music), false), "70%");
        assert!(!s.crosshair && s.subtitles && !s.dialogue_subtitles);
        assert!(s.save_on_rest && !s.save_on_wait && !s.true_iron_sights && s.ds4);
        assert_eq!(s.value(Row::Ds4, false), "On");
        assert_eq!(Settings::read(&s.write()), s);
        assert_eq!(s.value(Row::Difficulty, false), "Very Hard");
        assert_eq!(s.value(Row::Hardcore, true), "On");
    }

    #[test]
    fn the_quality_goes_round_and_is_kept() {
        let mut s = Settings::read("brightness 5\n");
        assert_eq!((s.quality, Row::Quality.group()), (Choice::Auto, Group::Performance));
        s.step(Row::Quality, -1);
        assert_eq!((s.quality, s.value(Row::Quality, false).as_str()), (Choice::High, "High"));
        assert_eq!(Settings::read(&s.write()), s);
        // Off unless asked for, whatever an older file says.
        assert_eq!(Settings::read("smooth_edges 1\nsoft_edges 1\n").edges, 0);
        s.step(Row::SmoothEdges, 1);
        assert_eq!((s.edges, s.value(Row::SmoothEdges, false).as_str()), (1, "On"));
        assert_eq!(Settings::read("edges 2\n").edges, 1, "the whole picture's, of an older file");
        assert_eq!(Settings::read(&s.write()), s);
        s.step(Row::Quality, 1);
        assert_eq!((s.quality, Settings::read("quality 9\n").quality), (Choice::Auto, Choice::Auto));
    }

    #[test]
    fn the_performance_page_goes_round_and_is_kept() {
        let mut s = Settings::read("quality 2\n");
        assert_eq!((s.object_scale(), s.most_shadows(), s.glow, s.auto_detail), (1.0, usize::MAX, true, true), "as before");
        for (row, by, says) in [(Row::Resolution, 1, "Full"), (Row::Resolution, 1, "90%"), (Row::Objects, -1, "Near"), (Row::Shadows, 1, "Off"), (Row::Glow, 1, "Off"), (Row::AutoDetail, 1, "Off")] {
            assert_eq!(row.group(), Group::Performance);
            s.step(row, by);
            assert_eq!(s.value(row, false), says);
        }
        assert_eq!((s.object_scale(), s.most_shadows(), s.world_size()), (0.65, 0, Some(0.9)));
        assert_eq!(Settings::read(&s.write()), s);
        assert_eq!(Settings::read("shadows 9\nobjects 7\nedges 3\n"), Settings::default());
        // The pages come in their order, each row on its own page.
        let groups: Vec<_> = ROWS.iter().map(|r| r.group() as usize).collect();
        assert!(groups.windows(2).all(|w| w[0] == w[1] || w[0] + 1 == w[1]));
    }

    #[test]
    fn an_old_settings_file_keeps_the_new_rows_default() {
        let s = Settings::read("difficulty 3\nlook 5\ninvert_y 0\ngyro 1\n");
        assert_eq!((s.difficulty, s.hud_color, s.crosshair, s.subtitles), (3, 0, true, true));
        assert_eq!(s.value(Row::Volume(Volume::Effects), false), "100%");
        assert!(s.dialogue_subtitles && s.save_on_travel && s.true_iron_sights && !s.ds4);
    }
}
