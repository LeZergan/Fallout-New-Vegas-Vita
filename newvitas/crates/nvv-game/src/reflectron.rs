//! The race menu as the PC game has it: the lists of `RaceSexMenu::_Create` (0x007acb60) and
//! `AddFaceSliders` (0x007afaf0) on the Reflectron's right screen, laid out as
//! `menus\chargen\race_sex_menu.xml` does, in the game's own words (its `sRSM…` settings)
//! and font (5, fixedsys) and the terminal's colour. What a choice changes is
//! [`crate::creator`]'s.
//!
//! The lists keep the original's numbers: 0 sex, 1 race, 2 face, 3 hair (the machine's four
//! buttons, each led to from the one before), 4 customize, 5 hair styles, 6 hair colour,
//! 7 facial hair, 8 eye colour, 9 shape, 10–18 the shape's regions, 19 tone.

use crate::creator::{Creator, FSlider, Limit, Pick, RaceMenu, Row, Space};
use glam::{Mat4, Vec3, Vec4};
use nvv_render::reflectron::{Rect, Reflectron};
use nvv_render::thirdperson::PlayerBody;
use nvv_render::ui::{Align, Ui};
use nvv_render::{Lighting, Renderer};

pub const SEX: usize = 0;
pub const RACE: usize = 1;
pub const FACE: usize = 2;
pub const HAIR: usize = 3;
const CUSTOMIZE: usize = 4;
const STYLES: usize = 5;
const COLOUR: usize = 6;
const BEARDS: usize = 7;
const EYES: usize = 8;
const SHAPE: usize = 9;
const TONE: usize = 19;

/// The lists' names [`_Create`'s name table].
const NAMES: [&str; 20] = [
    "sRSMSex", "sRSMRace", "sRSMFace", "sRSMHair", "sRSMCustomize", "sRSMHairStyle", "sRSMHairColor", "sRSMFacialHair", "sRSMEyeColor", "sShape", "sRSMGeneral", "sForehead", "sBrow", "sEyes", "sNose", "sMouth", "sCheeks", "sJaw", "sChin", "sTone",
];

/// The shape controls offered: (its number among the controls file's symmetric shape
/// controls, its list, its name) [AddFaceSliders 0x007afaf0, `shape[]`; those in list 20
/// are not shown].
const SHAPES: [(usize, usize, &str); 31] = [
    (0, 12, "sRSMShapeOption01"),
    (1, 12, "sRSMShapeOption02"),
    (2, 12, "sRSMShapeOption03"),
    (3, 16, "sRSMShapeOption04"),
    (4, 16, "sRSMShapeOption05"),
    (6, 16, "sRSMShapeOption07"),
    (8, 18, "sRSMShapeOption09"),
    (9, 18, "sRSMShapeOption10"),
    (11, 18, "sRSMShapeOption12"),
    (13, 18, "sRSMShapeOption14"),
    (15, 13, "sRSMShapeOption16"),
    (16, 13, "sRSMShapeOption13"),
    (18, 13, "sRSMShapeOption19"),
    (21, 10, "sRSMShapeOption22"),
    (23, 10, "sRSMShapeOption06"),
    (24, 11, "sRSMShapeOption13"),
    (25, 11, "sRSMShapeOption14"),
    (26, 11, "sRSMShapeOption27"),
    (27, 17, "sRSMShapeOption11"),
    (28, 17, "sRSMShapeOption15"),
    (29, 17, "sRSMShapeOption30"),
    (30, 17, "sRSMShapeOption07"),
    (35, 15, "sRSMShapeOption36"),
    (39, 15, "sRSMShapeOption40"),
    (41, 14, "sRSMShapeOption42"),
    (43, 14, "sRSMShapeOption16"),
    (44, 14, "sRSMShapeOption45"),
    (45, 14, "sRSMShapeOption46"),
    (47, 14, "sRSMShapeOption48"),
    (49, 14, "sRSMShapeOption50"),
    (53, 14, "sRSMShapeOption54"),
];

/// The tone's controls in the order they are added (their number among the controls file's
/// symmetric texture controls) [AddFaceSliders, `tone[]` and the calls after the loop].
const TONES: [(usize, &str); 12] = [
    (29, "sRSMToneOption24"),
    (28, "sRSMToneOption01"),
    (30, "sRSMToneOption25"),
    (31, "sRSMToneOption26"),
    (8, "sRSMEyeSockets"),
    (9, "sEyebrows"),
    (18, "sEyeliner"),
    (27, "sNose"),
    (22, "sLips"),
    (5, "sRSMToneOption06"),
    (6, "sCheeks"),
    (3, "sBeard"),
];

/// What a line of a list does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Sex(bool),
    Race(usize),
    Hair(Option<u32>),
    Beard(Option<u32>),
    Eyes(u32),
    Open(usize),
    Random,
    /// A slider (or the presets, moved one by one).
    Slide(Row),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    /// One of a choice, and whether it is the one chosen (its filled square).
    pub chosen: Option<bool>,
    /// A slider's place and the words after its name.
    pub slider: Option<(f32, String)>,
    pub item: Item,
}

/// The button of the machine a list belongs to.
pub fn section(list: usize) -> usize {
    match list {
        0..=3 => list,
        STYLES | COLOUR | BEARDS => HAIR,
        _ => FACE,
    }
}

/// The sections a menu has.
pub fn sections(limit: Limit) -> &'static [usize] {
    match limit {
        Limit::All => &[SEX, RACE, FACE, HAIR],
        Limit::Barber => &[HAIR],
        Limit::Surgeon => &[FACE],
    }
}

/// The list Back goes to; none on the menu's first.
pub fn back_of(list: usize, limit: Limit) -> Option<usize> {
    match list {
        CUSTOMIZE => Some(FACE),
        EYES | SHAPE | TONE => Some(CUSTOMIZE),
        10..=18 => Some(SHAPE),
        STYLES | COLOUR | BEARDS => Some(HAIR),
        _ => {
            let s = sections(limit);
            s.iter().position(|&x| x == list).and_then(|i| i.checked_sub(1)).map(|i| s[i])
        }
    }
}

/// Where Next goes from a list: the next button's (a list under one first leads back to
/// its own), none where it is Done.
pub fn next_of(list: usize, limit: Limit) -> Option<usize> {
    let s = sections(limit);
    let i = s.iter().position(|&x| x == section(list))?;
    s.get(i + 1).copied()
}

/// The controls of one space that are not the age, in the file's order.
fn numbered(sliders: &[FSlider], space: Space) -> impl Iterator<Item = usize> + '_ {
    sliders.iter().enumerate().filter(move |(_, s)| !s.is_age() && s.space() == space).map(|(j, _)| j)
}

/// A list's title and lines. `t` gives a setting's words.
pub fn entries<'a>(c: &Creator, m: &RaceMenu, t: &dyn Fn(&str) -> String) -> (String, Vec<Entry>) {
    let p = &m.pick;
    let list = m.list.min(TONE);
    // The four buttons' lists are numbered when they lead to each other.
    let title = if list < 4 && m.limit == Limit::All { format!("{}. {}", list + 1, t(NAMES[list])) } else { t(NAMES[list]) };
    let mut out: Vec<Entry> = Vec::new();
    let choice = |label: String, on: bool, item: Item| Entry { label, chosen: Some(on), slider: None, item };
    let open = |l: usize| Entry { label: format!("{} >", t(NAMES[l])), chosen: None, slider: None, item: Item::Open(l) };
    let slide = |label: String, value: String, row: Row, f: f32| Entry { label, chosen: None, slider: Some((f, value)), item: Item::Slide(row) };
    let race = c.races_of(p.female).get(p.race).map_or(0, |r| r.0);
    let sliders = &c.fsliders[p.female as usize];
    match list {
        SEX => {
            out.push(choice(t("sMale"), !p.female, Item::Sex(false)));
            out.push(choice(t("sFemale"), p.female, Item::Sex(true)));
        }
        RACE => out.extend(c.races_of(p.female).iter().enumerate().map(|(i, r)| choice(r.3.clone(), i == p.race, Item::Race(i)))),
        FACE => {
            let n = c.faces_of(race, p.female).len();
            let custom = p.own.is_some() || !p.tweak.is_empty();
            out.push(slide(t("sRSMPreset"), if custom { t("sRSMCustom") } else { (p.face + 1).to_string() }, Row::Face, p.face as f32 / n.saturating_sub(1).max(1) as f32));
            out.push(open(CUSTOMIZE));
            out.push(Entry { label: t("sRSMRandomize"), chosen: None, slider: None, item: Item::Random });
            if let Some(j) = sliders.iter().position(FSlider::is_age) {
                out.push(slide(t("sRSMAge"), String::new(), Row::Slider(j), c.row_fraction(p, Row::Slider(j)).unwrap_or(0.5)));
            }
        }
        HAIR => {
            out.push(open(STYLES));
            out.push(open(COLOUR));
            if !p.female {
                out.push(open(BEARDS));
            }
        }
        CUSTOMIZE => out.extend([SHAPE, TONE, EYES].map(open)),
        STYLES => {
            out.push(choice(t("sBald"), p.hair.is_none(), Item::Hair(None)));
            out.extend(c.hairs_of(race, p.female).iter().map(|h| choice(h.name.clone(), p.hair == Some(h.id), Item::Hair(Some(h.id)))));
        }
        COLOUR => {
            let at = c.colours.iter().position(|x| *x == p.colour);
            out.push(slide(t("sRSMPreset"), at.map_or_else(|| t("sRSMCustom"), |i| (i + 1).to_string()), Row::HairColour, at.unwrap_or(0) as f32 / c.colours.len().saturating_sub(1).max(1) as f32));
            for (k, name) in ["sRSMRedAbbrev", "sRSMGreenAbbrev", "sRSMBlueAbbrev"].into_iter().enumerate() {
                out.push(slide(t(name), p.colour[k].to_string(), Row::Channel(k), f32::from(p.colour[k]) / 255.0));
            }
        }
        BEARDS => {
            out.push(choice(c.value(&Pick { female: false, beard: None, ..p.clone() }, 5), p.beard.is_none(), Item::Beard(None)));
            out.extend(c.beards.iter().map(|b| choice(b.2.clone(), p.beard == Some(b.0), Item::Beard(Some(b.0)))));
        }
        EYES => {
            let npc = c.preset(p).map_or(0, |x| x.npc);
            let mut eyes: Vec<u32> = c.eyes.keys().filter(|(n, _)| *n == npc).map(|(_, e)| *e).collect();
            eyes.sort();
            out.extend(eyes.into_iter().map(|e| choice(c.eye_names.get(&e).cloned().unwrap_or_default(), p.eyes == Some(e), Item::Eyes(e))));
        }
        SHAPE => out.extend((10..=18).map(open)),
        TONE => {
            let all: Vec<usize> = numbered(sliders, Space::Skin).collect();
            out.extend(TONES.iter().filter_map(|&(n, name)| all.get(n).map(|&j| slide(t(name), String::new(), Row::Slider(j), c.row_fraction(p, Row::Slider(j)).unwrap_or(0.5)))));
        }
        _ => {
            let all: Vec<usize> = numbered(sliders, Space::Shape).collect();
            out.extend(SHAPES.iter().filter(|s| s.1 == list).filter_map(|&(n, _, name)| all.get(n).map(|&j| slide(t(name), String::new(), Row::Slider(j), c.row_fraction(p, Row::Slider(j)).unwrap_or(0.5)))));
        }
    }
    (title, out)
}

/// Chooses a line (Open and Random are the caller's, which has the menu's state and the
/// chance).
pub fn choose(c: &Creator, m: &mut RaceMenu, item: Item) {
    match item {
        Item::Sex(f) if f != m.pick.female => c.change(m, Row::Sex, 1),
        Item::Race(i) if i != m.pick.race => {
            let by = i as i32 - m.pick.race as i32;
            c.change(m, Row::Race, by);
        }
        Item::Hair(h) => m.pick.hair = h,
        Item::Beard(b) => m.pick.beard = b,
        Item::Eyes(e) => m.pick.eyes = Some(e),
        _ => {}
    }
}

// ---------------------------------------------------------------- the right screen

/// The menu's own units [race_sex_menu.xml: NOGLOW_BRANCH, RSM_Background's bounds,
/// RSM_list_item, RSM_slider_option and their parts].
const WIDE: f32 = 340.0;
const HIGH: f32 = 500.0;
const TOP: f32 = 80.0;
const BOTTOM: f32 = 336.0;
const ROW_X: f32 = 10.0;
const ROW_W: f32 = 320.0;
const LIST_H: f32 = 36.0;
const SLIDER_H: f32 = 64.0;
const TITLE_Y: f32 = 20.0;
const TEXT_Y: f32 = 9.0;
const BAR_Y: f32 = 49.0;
const BUTTON_Y: f32 = BOTTOM + 4.0;
/// A slider's bar: half the row, in its middle.
const BAR_X: f32 = ROW_X + ROW_W * 0.25;
const BAR_W: f32 = ROW_W * 0.5;
const FONT: u32 = 5;
/// `iSystemColorTerminal…` (33, 231, 121) [Fallout_default.ini].
const GREEN: [f32; 4] = [33.0 / 255.0, 231.0 / 255.0, 121.0 / 255.0, 1.0];

fn dim(brightness: f32) -> [f32; 4] {
    let k = brightness / 255.0;
    [GREEN[0] * k, GREEN[1] * k, GREEN[2] * k, 1.0]
}

/// The machine's right screen.
#[derive(Clone, Copy, Debug)]
pub struct Screen(pub Rect);

/// What a touch is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Row(usize),
    /// A slider's bar, at this share of it.
    Bar(usize, f32),
    Up,
    Down,
    Back,
    Next,
}

/// The lines shown, from the first: (line, its top, its height).
fn shown(rows: &[Entry], at: usize) -> Vec<(usize, f32, f32)> {
    let high = |e: &Entry| if e.slider.is_some() { SLIDER_H } else { LIST_H };
    // As little scrolled as shows the line the player is on.
    let mut first = 0;
    while first < at && rows[first..=at.min(rows.len().saturating_sub(1))].iter().map(high).sum::<f32>() > BOTTOM - TOP {
        first += 1;
    }
    let mut y = TOP;
    let mut out = Vec::new();
    for (i, e) in rows.iter().enumerate().skip(first) {
        let h = high(e);
        if y + h > BOTTOM {
            break;
        }
        out.push((i, y, h));
        y += h;
    }
    out
}

impl Screen {
    fn k(&self) -> (f32, f32) {
        (self.0[2] / WIDE, self.0[3] / HIGH)
    }

    fn rect(&self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, c: [f32; 4]) {
        let (kx, ky) = self.k();
        ui.rect(self.0[0] + x * kx, self.0[1] + y * ky, w * kx, h * ky, c);
    }

    /// A line with its top at `y`, no wider than `most`.
    fn text(&self, ui: &mut Ui, x: f32, y: f32, most: f32, align: Align, s: &str) {
        let (kx, ky) = self.k();
        let k = kx.min(ky);
        let wide = ui.measure(FONT, k, s);
        let k = if wide > most * kx { k * most * kx / wide } else { k };
        ui.text(FONT, self.0[0] + x * kx, self.0[1] + y * ky, k, GREEN, align, s);
    }

    /// Draws a list. `back` and `next` are the words of the two buttons under it.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, ui: &mut Ui, background: Option<usize>, title: &str, rows: &[Entry], at: usize, back: Option<&str>, next: &str) {
        let r = self.0;
        self.rect(ui, 0.0, 0.0, WIDE, HIGH, [0.0, 0.0, 0.0, 1.0]);
        if let Some(b) = background {
            ui.image(b, r[0], r[1], r[2], r[3], [0.0, 0.0, 1.0, 1.0], dim(90.0));
        }
        self.text(ui, ROW_X + 8.0, TITLE_Y + TEXT_Y, ROW_W - 16.0, Align::Left, title);
        let shown = shown(rows, at);
        for &(i, y, h) in &shown {
            let e = &rows[i];
            if i == at {
                self.rect(ui, ROW_X, y, ROW_W, h, dim(64.0));
            }
            let x = match e.chosen {
                // The square and ten units after it.
                Some(on) => {
                    if on {
                        self.rect(ui, ROW_X + 8.0, y + 12.0, 16.0, 16.0, GREEN);
                    }
                    38.0
                }
                None if e.slider.is_some() => 10.0,
                None => 8.0,
            };
            let label = match &e.slider {
                Some((_, v)) if !v.is_empty() => format!("{} {v}", e.label),
                _ => e.label.clone(),
            };
            self.text(ui, ROW_X + x, y + TEXT_Y, ROW_W - x - 6.0, Align::Left, &label);
            if let Some((f, _)) = e.slider {
                self.rect(ui, BAR_X, y + BAR_Y, BAR_W, 2.0, GREEN);
                let ty = y + BAR_Y - 11.0;
                self.text(ui, BAR_X - 2.0, ty, 30.0, Align::Right, "<");
                self.text(ui, BAR_X + BAR_W + 2.0, ty, 30.0, Align::Left, ">");
                self.rect(ui, BAR_X + BAR_W * f.clamp(0.0, 1.0) - 2.0, y + BAR_Y - 9.0, 4.0, 20.0, GREEN);
            }
        }
        // The arrows over and under a list longer than the screen.
        let mid = WIDE * 0.5;
        if shown.first().is_some_and(|s| s.0 > 0) {
            for k in 0..6 {
                self.rect(ui, mid - 2.0 - 2.0 * k as f32, 64.0 + 2.0 * k as f32, 4.0 + 4.0 * k as f32, 2.0, GREEN);
            }
        }
        if shown.last().is_some_and(|s| s.0 + 1 < rows.len()) {
            for k in 0..6 {
                self.rect(ui, mid - 2.0 - 2.0 * k as f32, BUTTON_Y + 10.0 - 2.0 * k as f32, 4.0 + 4.0 * k as f32, 2.0, GREEN);
            }
        }
        if let Some(b) = back {
            self.text(ui, 40.0, BUTTON_Y + 14.0, 130.0, Align::Left, b);
        }
        self.text(ui, WIDE - 40.0, BUTTON_Y + 14.0, 130.0, Align::Right, next);
    }

    /// What is under a point of the screen.
    pub fn touch(&self, rows: &[Entry], at: usize, x: f32, y: f32) -> Option<Touch> {
        let (kx, ky) = self.k();
        let (x, y) = ((x - self.0[0]) / kx, (y - self.0[1]) / ky);
        if !(0.0..WIDE).contains(&x) {
            return None;
        }
        let shown = shown(rows, at);
        for &(i, top, h) in &shown {
            if (top..top + h).contains(&y) {
                let bar = rows[i].slider.is_some() && y > top + LIST_H * 0.7 && (BAR_X - 14.0..BAR_X + BAR_W + 14.0).contains(&x);
                return Some(if bar { Touch::Bar(i, ((x - BAR_X) / BAR_W).clamp(0.0, 1.0)) } else { Touch::Row(i) });
            }
        }
        if y < TOP {
            return shown.first().is_some_and(|s| s.0 > 0).then_some(Touch::Up);
        }
        if (BUTTON_Y..BUTTON_Y + 60.0).contains(&y) {
            return Some(if x < WIDE * 0.4 {
                Touch::Back
            } else if x > WIDE * 0.6 {
                Touch::Next
            } else {
                Touch::Down
            });
        }
        None
    }
}

/// Where the face, the menu and the buttons are: the machine's, else (a cook without it)
/// side by side on the plain screen.
pub fn screens(machine: Option<&Reflectron>) -> (Rect, Screen, [Rect; 4]) {
    match machine {
        Some(r) => (r.face, Screen(r.menu), r.buttons),
        None => ([60.0, 22.0, 440.0, 440.0], Screen([560.0, 22.0, 340.0, 500.0]), std::array::from_fn(|k| [60.0 + 110.0 * k as f32, 490.0, 100.0, 24.0])),
    }
}

/// Done's question and its two answers [`_Create`: `sRSMConfirmDone` and what the menu
/// changes].
pub fn question(ui: &Ui, limit: Limit) -> (String, String, String) {
    let what = ui.string(match limit {
        Limit::All => "sRSMCharacter",
        Limit::Barber => "sRSMHair",
        Limit::Surgeon => "sRSMFace",
    });
    (format!("{} {}?", ui.string("sRSMConfirmDone"), what.to_lowercase()), ui.string("sYes").to_string(), ui.string("sNo").to_string())
}

/// The player's body on the left screen, facing the camera, framed on the face (`zoom` 0) or
/// the whole body (1) [NVForever character-creator.md §5: the face at 42 units turned 0.15,
/// the body at 175; the point looked at follows], lit by the menu's
/// own lamp, a neutral grey of 0.75 (@fnv 0x007fc970, forenderedmenuracesex.cpp:
/// `SetEffectColor(0.75, 0.75, 0.75)`), from above and to the left; the fill is a hypothesis.
fn draw_face(r: &mut Renderer, body: Option<&mut PlayerBody>, window: Rect, tilt: f32, zoom: f32) {
    let whole = r.begin_window(window, [960.0, 544.0]);
    if let Some(b) = body {
        let dist = 42.0 + (200.0 - 42.0) * zoom;
        let tilt = tilt + 0.05;
        let turn = 0.15 * (1.0 - zoom);
        let at = Vec3::new(0.0, 0.0, 120.0 - 2.0 - 52.0 * zoom);
        let eye = at + Vec3::new(turn.sin() * dist * tilt.cos(), turn.cos() * dist * tilt.cos(), dist * tilt.sin());
        let vp = Mat4::perspective_rh_gl(38f32.to_radians(), window[2] / window[3], 1.0, 2000.0) * Mat4::look_at_rh(eye, at, Vec3::Z);
        let key = Vec3::new(-0.6, 0.9, 0.7).normalize();
        let light = Lighting { sun_dir: key, sun_col: Vec3::splat(0.75), ambient: Vec3::splat(0.45), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        r.begin_overlay();
        b.draw_portrait(r, &vp, &[Vec4::ZERO; 6], eye, &light);
        r.end();
    }
    r.end_window(whole);
}

/// The whole menu: the face and the list on the machine's two screens, the machine over
/// them, its buttons' words, the question over all.
#[allow(clippy::too_many_arguments)]
pub fn draw(r: &mut Renderer, ui: &mut Ui, machine: Option<&Reflectron>, c: &Creator, m: &RaceMenu, body: Option<&mut PlayerBody>, tilt: f32, zoom: f32) {
    let (face, screen, buttons) = screens(machine);
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 1.0]);
    ui.rect(face[0], face[1], face[2], face[3], [0.012, 0.03, 0.02, 1.0]);
    ui.draw(r);
    draw_face(r, body, face, tilt, zoom);
    // What ran over the window's edges.
    let (right, bottom) = (face[0] + face[2], face[1] + face[3]);
    for [x, y, w, h] in [[0.0, 0.0, 960.0, face[1]], [0.0, bottom, 960.0, 544.0 - bottom], [0.0, face[1], face[0], face[3]], [right, face[1], 960.0 - right, face[3]]] {
        ui.rect(x, y, w, h, [0.0, 0.0, 0.0, 1.0]);
    }
    let (title, rows) = entries(c, m, &|k: &str| ui.string(k).to_string());
    // With the pad's buttons that work them, as the other screens' hints.
    let back = back_of(m.list, m.limit).map(|_| format!("(O) {}", ui.string("sBack")));
    let next = format!("{} (TRIANGLE)", ui.string(if next_of(m.list, m.limit).is_some() { "sNext" } else { "sDone" }));
    screen.draw(ui, machine.and_then(|r| r.background), &title, &rows, m.row, back.as_deref(), &next);
    ui.draw(r);
    if let Some(x) = machine {
        x.draw(r, section(m.list));
    }
    // The buttons' words are in the model's own texture; without it they are written.
    if machine.is_none() {
        for (b, k) in buttons.iter().zip(NAMES) {
            let t = ui.string(k).to_string();
            // As large as the plate takes, smaller where the word is long.
            let k = (b[2] * 0.9 / ui.measure(2, 1.0, &t).max(1.0)).min(b[3] / 34.0);
            ui.text(2, b[0] + b[2] * 0.5, b[1] + b[3] * 0.5 - ui.baseline(2, k) * 0.62, k, [0.86, 0.89, 0.89, 1.0], Align::Center, &t);
        }
    }
    if m.confirm {
        let (q, yes, no) = question(ui, m.limit);
        crate::menus::draw_message(ui, "", &q, &[&yes, &no], Some(usize::from(!m.yes)), None);
    }
    ui.draw(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creator() -> Creator {
        let mut text = String::from(
            "race 00000019 0 - Caucasian\nrace 00000019 1 - Caucasian\nrace 00000020 0 - Asian\npreset 00000019 0 0 00000100 f b h - - - - 0,0 0 0 One\npreset 00000020 0 0 00000101 f b h - - - - 0,0 0 0 Two\npreset 00000019 1 0 00000102 f b h - - - - 0,0 0 0 Three\nhair 00000019 0 00000200 m - Wavy\n",
        );
        for s in 0..2 {
            for (space, n) in [("S", 55), ("T", 33)] {
                for k in 0..n {
                    text += &format!("fslider {s} 0 -1 1 0 {space}:1,0 G|A{k}|a|b\n");
                }
            }
        }
        Creator::read(&text)
    }

    #[test]
    fn the_lists_are_the_original_ones() {
        let c = creator();
        let t = |k: &str| k.to_string();
        let mut m = RaceMenu::new(c.pick_of(false, 0, 0).unwrap());
        let (title, e) = entries(&c, &m, &t);
        assert_eq!((title.as_str(), e.len()), ("1. sRSMSex", 2));
        assert_eq!(e[0].chosen, Some(true));
        // Every shape control is in one of the nine regions, every tone control in one list.
        let mut shapes = 0;
        for l in 10..=18 {
            m.list = l;
            let n = entries(&c, &m, &t).1.len();
            assert!(n >= 2, "list {l}");
            shapes += n;
        }
        m.list = TONE;
        assert_eq!((shapes, entries(&c, &m, &t).1.len()), (31, 12));
        // The choices change the pick.
        choose(&c, &mut m, Item::Race(1));
        assert_eq!(m.pick.race, 1);
        choose(&c, &mut m, Item::Hair(Some(0x200)));
        assert_eq!(m.pick.hair, Some(0x200));
    }

    #[test]
    fn back_and_next_lead_through_the_menu() {
        assert_eq!(back_of(SEX, Limit::All), None);
        assert_eq!(back_of(14, Limit::All), Some(SHAPE));
        assert_eq!(back_of(FACE, Limit::Surgeon), None);
        assert_eq!(next_of(SEX, Limit::All), Some(RACE));
        assert_eq!(next_of(TONE, Limit::All), Some(HAIR));
        assert_eq!(next_of(STYLES, Limit::Barber), None);
    }

    #[test]
    fn the_line_chosen_is_always_shown_and_touched() {
        let rows: Vec<Entry> = (0..12).map(|i| Entry { label: i.to_string(), chosen: None, slider: (i % 2 == 0).then(|| (0.5, String::new())), item: Item::Random }).collect();
        let s = Screen([100.0, 50.0, 340.0, 500.0]);
        for at in 0..rows.len() {
            let &(_, y, h) = shown(&rows, at).iter().find(|r| r.0 == at).expect("shown");
            assert!(y >= TOP && y + h <= BOTTOM);
            assert_eq!(s.touch(&rows, at, 100.0 + 20.0, 50.0 + y + 4.0), Some(Touch::Row(at)));
            if rows[at].slider.is_some() {
                assert_eq!(s.touch(&rows, at, 100.0 + 170.0, 50.0 + y + BAR_Y), Some(Touch::Bar(at, 0.5)));
            }
        }
    }
}
