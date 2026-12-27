// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooker in a window. It runs nvv-cooker.exe beside it with `--ui` and shows what that tells (report.rs there):
//! the game found, the mods, and while it cooks how far it is, how fast it goes and how long it still takes.
//! Options given to it go on to the cooker (`--out`, `--steps`, ...).
#![windows_subsystem = "windows"]

mod cooker;
#[allow(dead_code)]
#[path = "../../nvv-cooker/src/find.rs"]
mod find;

use cooker::{Cooker, Sample, Stage};
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, RichText, Sense, Stroke, Theme, Ui, Vec2};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The colours of one theme.
#[derive(Clone, Copy)]
struct Look {
    back: Color32,
    card: Color32,
    line: Color32,
    text: Color32,
    dim: Color32,
    accent: Color32,
    /// Text on the accent.
    on: Color32,
    good: Color32,
    bad: Color32,
}

const fn c(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const DARK: Look = Look { back: c(0x161513), card: c(0x211f1c), line: c(0x35322d), text: c(0xf2eee6), dim: c(0xa8a196), accent: c(0xf0a63c), on: c(0x1c1508), good: c(0x6cc287), bad: c(0xf08070) };
const LIGHT: Look = Look { back: c(0xf8f6f2), card: c(0xffffff), line: c(0xddd8ce), text: c(0x23201b), dim: c(0x6a645a), accent: c(0xa85f00), on: c(0xffffff), good: c(0x23713e), bad: c(0xb3362a) };

fn look(ui: &Ui) -> Look {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

fn dress(ctx: &egui::Context) {
    // Windows' own letters (Latin, Cyrillic, Greek); egui's stand in for what they lack.
    let mut fonts = egui::FontDefinitions::default();
    let windows = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("Fonts");
    if let Ok(font) = std::fs::read(windows.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), egui::FontData::from_owned(font).into());
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    ctx.set_fonts(fonts);
    for (theme, l) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            let v = &mut s.visuals;
            v.panel_fill = l.back;
            v.window_fill = l.card;
            v.extreme_bg_color = l.card;
            v.override_text_color = Some(l.text);
            v.selection.bg_fill = l.accent;
            v.selection.stroke = Stroke::new(1.0, l.on);
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = CornerRadius::same(6);
                w.weak_bg_fill = l.card;
                w.bg_fill = l.card;
                w.bg_stroke = Stroke::new(1.0, l.line);
                w.fg_stroke = Stroke::new(1.5, l.text);
                w.expansion = 0.0;
            }
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, l.dim);
            v.widgets.active.bg_stroke = Stroke::new(1.0, l.accent);
            s.spacing.item_spacing = Vec2::new(8.0, 6.0);
            s.spacing.button_padding = Vec2::new(12.0, 6.0);
            for (_, f) in s.text_styles.iter_mut() {
                f.size = f.size.max(14.0);
            }
        });
    }
}

/// "3 min 05 s", "1 h 12 min".
fn exact(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// A guess is not said to the second.
fn about(secs: f32) -> String {
    match secs {
        s if s < 50.0 => "less than a minute".to_string(),
        s if s < 3570.0 => format!("about {} min", (s / 60.0).round().max(1.0)),
        s => {
            let m = (s / 300.0).round() as u32 * 5;
            format!("about {} h {:02} min", m / 60, m % 60)
        }
    }
}

fn size(bytes: f64) -> String {
    if bytes < 1e9 { format!("{:.0} MB", bytes / 1e6) } else { format!("{:.1} GB", bytes / 1e9) }
}

/// A step's name in the list, as anyone would say it.
fn plain(step: &str) -> &str {
    match step {
        "logic" | "gamesnap" => "game rules",
        "survey" => "a first look",
        "navpieces" | "navcook" => "walking paths",
        "lips" => "lip movements",
        "voices" => "voices",
        "music" | "soun" | "ambient" | "footsteps" => "sounds and music",
        "radio" => "radio",
        "objects" | "loose" | "pools" | "destruct" => "objects",
        "loot" | "arms" | "lockpick" | "lockmat" => "items",
        "weapons" | "firstperson" | "scopes" => "weapons",
        "actors" | "creator" | "idles" => "people",
        "creatureattacks" | "hostility" | "spawns" => "creatures",
        "gore" | "marks" | "blastfx" | "placedfx" | "impactfx" | "weatherfx" | "imads" => "effects",
        "dialogue" => "conversations",
        "world" | "places" | "air" | "lamps" | "opening" => "the world",
        "texpak" | "newer" => "textures",
        "finer" => "sharper textures",
        "pipboy" | "loading" | "pictures" | "cjkfont" | "achievements" => "screens",
        "copy" => "copying to the Vita",
        other => other,
    }
}

struct App {
    cooker: Cooker,
    /// "Stop?" is asked; true when the window was to be closed.
    asked: Option<bool>,
    was_busy: bool,
}

impl eframe::App for App {
    /// Also while the window is minimised, when nothing is drawn.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.cooker.listen();
        #[cfg(feature = "shots")]
        self.shot(ctx);
        let busy = self.cooker.busy();
        if self.was_busy && !busy {
            // Blinks in the taskbar when it is over.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        self.was_busy = busy;
        let title = match (&self.cooker.stage, self.cooker.sample.as_ref()) {
            (Stage::Cooking, Some(s)) => format!("{:.0}% - Fallout: New Vegas Cooker", s.part * 100.0),
            _ => "Fallout: New Vegas Cooker".to_string(),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        // The cooker tells how it goes once a second.
        ctx.request_repaint_after(Duration::from_millis(if self.cooker.busy() { 250 } else { 2000 }));
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        // Here and not in logic(): a hidden window's events there are the last shown frame's over again.
        let ctx = ui.ctx().clone();
        let busy = self.cooker.busy();
        if ctx.input(|i| i.viewport().close_requested()) && busy {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.asked = Some(true);
        }
        if !busy {
            self.asked = None;
            // Dropped on the window: the game's folder, or mods.
            let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
            if let Some(g) = dropped.iter().find(|p| find::is_game(p)) {
                self.cooker.look(Some(g));
            } else {
                self.cooker.add_mods(dropped);
            }
            if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) {
                self.cooker.look_again();
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(look(ui).back).inner_margin(24)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.cooker.stage {
                Stage::Looking if self.cooker.game.is_empty() || self.cooker.unpacking => {
                    ui.add_space(150.0);
                    let what = if self.cooker.unpacking { self.cooker.said.clone() } else { "Looking for the game ...".to_string() };
                    ui.vertical_centered(|ui| ui.label(RichText::new(what).color(look(ui).dim)));
                }
                Stage::Cooking => self.cooking(ui),
                Stage::Looking => {
                    ui.add_enabled_ui(false, |ui| self.still(ui));
                }
                _ => self.still(ui),
            });
        });
    }
}

/// For checking the window's looks (never in a player's build): NVV_SHOT names the picture (.ppm) taken after NVV_SHOT_AT
/// seconds, NVV_SHOT_DO presses `cook`, `copy` or `stop` before, NVV_SHOT_THEME is `light` or `dark`.
#[cfg(feature = "shots")]
impl App {
    fn shot(&mut self, ctx: &egui::Context) {
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        ctx.set_theme(if var("NVV_SHOT_THEME") == "light" { Theme::Light } else { Theme::Dark });
        ctx.request_repaint_after(Duration::from_millis(50));
        let (t, at) = (ctx.input(|i| i.time), var("NVV_SHOT_AT").parse::<f64>().unwrap_or(2.0));
        let act = var("NVV_SHOT_DO");
        if t > 0.8 && self.cooker.sample.is_none() && matches!(self.cooker.stage, Stage::Ready) && !act.is_empty() {
            self.cooker.cook(act == "copy", &[]);
        }
        if act == "stop" && t > at - 1.0 && self.cooker.busy() {
            self.asked = Some(false);
        }
        if t > at {
            ctx.request_screenshot(move |i| {
                let mut out = format!("P6 {} {} 255\n", i.width(), i.height()).into_bytes();
                i.pixels().iter().for_each(|p| out.extend([p.r(), p.g(), p.b()]));
                let _ = std::fs::write(std::env::var("NVV_SHOT").unwrap_or_default(), out);
                std::process::exit(0);
            });
        }
    }
}

impl App {
    fn still(&mut self, ui: &mut Ui) {
        let l = look(ui);
        let k = &self.cooker;
        let (head, color, under) = match k.shown() {
            _ if k.parts.is_some() && !k.more => ("The game is still packed".to_string(), l.text, "This copy, or a part of it, is still in the files it was downloaded in. The cooker can unpack it beside them.".to_string()),
            Stage::Done { copied: true, secs } => ("Copied to the Vita".to_string(), l.good, format!("It took {}. Start Fallout: New Vegas on the Vita.", exact(*secs))),
            Stage::Done { secs, .. } => ("Done".to_string(), l.good, format!("It took {}. Next: press Copy to the Vita, or drag the folder \"fnv\" into ux0:data.", exact(*secs))),
            Stage::Stopped => ("Stopped".to_string(), l.text, "Finished steps are kept: Cook goes on from there.".to_string()),
            Stage::Failed(why) => ("It did not work".to_string(), l.bad, why.clone()),
            _ if k.game.is_empty() => ("Where is the game?".to_string(), l.text, "Fallout: New Vegas was not found. Choose its folder.".to_string()),
            _ if k.ready && k.any_mods() && k.mods_guess > 0.0 => ("The game is cooked".to_string(), l.text, format!("The new mods take {}. The game's data stays as it is.", about(k.mods_guess))),
            _ if k.ready && k.any_mods() => ("The game and the mods are cooked".to_string(), l.text, "Copy them to the Vita, then choose a mod there under MODS.".to_string()),
            _ if k.ready => ("The game is cooked".to_string(), l.text, "Add mods below, or copy it to the Vita.".to_string()),
            _ if k.replaces => ("Ready to cook".to_string(), l.text, format!("{}. The data there is of another copy of the game and will be replaced.", first_up(&about(k.guess)))),
            _ => ("Ready to cook".to_string(), l.text, format!("{} on this PC. You can go on using it meanwhile.", first_up(&about(k.guess)))),
        };
        ui.label(RichText::new(head).size(30.0).color(color));
        ui.label(RichText::new(under).color(l.dim));
        if !k.left.is_empty() {
            ui.label(RichText::new(format!("Left out, because it did not cook: {}. The log says why.", k.left.join(", "))).color(l.bad));
        }
        if !k.lacks.is_empty() && !k.game.is_empty() {
            ui.label(RichText::new(&k.lacks).color(l.bad));
        }
        ui.add_space(14.0);

        let (mut game, mut out, mut open) = (false, false, None);
        let unpack = k.parts.as_ref().is_some_and(|p| wide(ui, &format!("Unpack the rest of the game ({})", size(p.1 as f64)), !k.more));
        if !k.game.is_empty() {
            row(ui, "Game", &k.game, &format!("{}, {} of {} add-ons", k.text(), k.addons.0, k.addons.1), "Change", || game = true);
        } else if wide(ui, "Choose the game's folder", k.parts.is_none() || k.more) {
            game = true;
        }
        let room = k.free.map_or(String::new(), |f| format!("{} free", size(f as f64)));
        row(ui, "Save to", &k.out.to_string_lossy(), &room, "Change", || out = true);
        if !k.ready && k.free.zip(k.room).is_some_and(|(f, r)| f < r) {
            ui.label(RichText::new(format!("Not enough room: about {} are needed while cooking.", size(k.room.unwrap_or(0) as f64))).color(l.bad));
        }

        ui.add_space(8.0);
        let (was, mut gameos) = (k.gameos(), k.gameos());
        ui.horizontal(|ui| {
            ui.label(RichText::new("For").color(l.dim));
            ui.radio_value(&mut gameos, true, "GameOS");
            ui.radio_value(&mut gameos, false, "Clean");
        });
        let what = if gameos { "Sharper people, clothes and walls. About 450 MB more." } else { "The game alone, for a Vita without GameOS. No additions." };
        ui.label(RichText::new(what).size(13.0).color(l.dim));

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mods").color(l.dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Open folder").on_hover_text("Put mods and translations here, as downloaded").clicked() {
                    open = Some(k.mods_dir());
                }
            });
        });
        let (mut switch, mut shift) = (None, None);
        if k.mods.is_empty() {
            ui.label(RichText::new("None. Drop mods or a translation here (.zip, .7z, .rar, .esp).").color(l.dim));
        } else if k.mods.len() > 1 {
            ui.label(RichText::new("Each gets a folder of its own, and one more holds all of them together. Where two change the same thing, the lower one wins.").size(13.0).color(l.dim));
        }
        for (i, (on, name, bytes)) in k.mods.iter().enumerate() {
            let mut now = *on;
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if k.mods.len() > 1 {
                        for (down, sign) in [(true, "↓"), (false, "↑")] {
                            let can = if down { i + 1 < k.mods.len() } else { i > 0 };
                            if ui.add_enabled(can, egui::Button::new(sign).small()).on_hover_text(if down { "Later" } else { "Earlier" }).clicked() {
                                shift = Some((i, down));
                            }
                        }
                    }
                    if *bytes > 0 {
                        ui.label(RichText::new(format!("cooked, {}", size(*bytes as f64))).size(13.0).color(l.good));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if ui.add(egui::Checkbox::new(&mut now, name)).changed() {
                            switch = Some((i, now));
                        }
                    });
                });
            });
        }
        if !k.note.is_empty() {
            ui.label(RichText::new(&k.note).color(l.dim));
        }
        ui.add_space(16.0);

        let (mut cook, mut copy, mut only, mut newer) = (false, false, false, false);
        if !k.game.is_empty() && !k.adding() {
            let label = match k.shown() {
                Stage::Failed(_) => "Try again",
                Stage::Stopped => "Go on",
                _ if k.ready => "Cook the mods",
                _ => "Cook",
            };
            let first = !k.ready || k.card.is_none();
            if let (true, Some(card)) = (k.ready, &k.card) {
                copy = wide(ui, &format!("Copy to the Vita ({card})"), true);
            }
            // With the game cooked there is nothing to do without mods.
            if !k.ready || k.any_mods() {
                cook = wide(ui, label, first);
            }
            if k.ready && k.any_mods() && k.card.is_some() {
                only = ui.button("Copy only the mods").on_hover_text("When the game's data is on the Vita already").clicked();
            }
            if k.ready && k.card.is_none() {
                ui.label(RichText::new("To copy: on the Vita open VitaShell, press SELECT, connect USB. Then use the button, or drag the folder \"fnv\" into \"data\".").color(l.dim));
            }
        }
        if k.ready || matches!(k.shown(), Stage::Failed(_)) {
            ui.horizontal(|ui| {
                if k.ready && ui.button("Show the files").clicked() {
                    open = Some(k.for_card());
                }
                if k.ready && k.newer > 0 {
                    let time = about(k.newer_takes);
                    newer = ui.button(format!("Update the game's data ({time})")).on_hover_text("Some of it was left out, or this cooker makes it better than the one it was made with. Not needed to play: what is there goes on working. Only what changed is made again, and the ticked mods after it.").clicked();
                }
                let log = k.out.join("cook-log.txt");
                if log.is_file() && ui.button("Show the log").clicked() {
                    open = Some(log);
                }
            });
        }

        if let Some(p) = open {
            cooker::show(&p);
        }
        if gameos != was {
            self.cooker.set_gameos(gameos);
        }
        if let Some((i, on)) = switch {
            self.cooker.switch(i, on);
        }
        if let Some((i, down)) = shift {
            self.cooker.shift(i, down);
        }
        if unpack {
            self.cooker.unpack();
        } else if game {
            if let Some(p) = rfd::FileDialog::new().set_title("The folder of Fallout: New Vegas").pick_folder() {
                self.cooker.look(Some(&p));
            }
        } else if out {
            if let Some(p) = rfd::FileDialog::new().set_title("Where the Vita's data goes").pick_folder() {
                self.cooker.save_to(&p);
            }
        } else if only {
            self.cooker.cook(true, &["--mods-only"]);
        } else if newer {
            self.cooker.cook(false, &["--update-game"]);
        } else if cook || copy {
            self.cooker.cook(copy, &[]);
        }
    }

    fn cooking(&mut self, ui: &mut Ui) {
        let l = look(ui);
        let none = Sample::default();
        let (k, known) = (&self.cooker, self.cooker.sample.is_some());
        let s = k.sample.as_ref().unwrap_or(&none);
        let copying = s.now.iter().any(|n| n == "copy");
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:.0}%", (s.part * 100.0).min(99.0))).size(46.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        let left = if known { format!("{} left", first_up(&about(s.left))) } else { "Getting ready ...".to_string() };
                        ui.label(RichText::new(left).size(18.0));
                        ui.label(RichText::new(if copying { "Copying to the Vita".to_string() } else if k.over_mods { k.mod_line() } else { "Cooking the game".to_string() }).color(l.dim));
                    });
                });
            });
        });
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
        ui.painter().rect_filled(bar, 5.0, l.line);
        if s.part > 0.0 {
            let mut full = bar;
            full.set_width((bar.width() * s.part).max(10.0));
            ui.painter().rect_filled(full, 5.0, l.accent);
        }
        ui.add_space(14.0);

        let gap = 10.0;
        let w = (ui.available_width() - gap * 3.0) / 4.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            tile(ui, w, "Processor", if copying { "-".to_string() } else { format!("{:.0}%", s.processor * 100.0) });
            tile(ui, w, "Memory", size(s.memory));
            tile(ui, w, if copying { "Copied" } else { "Steps" }, if copying { format!("{} of {}", size(s.done as f64 * 1048576.0), size(s.whole as f64 * 1048576.0)) } else { format!("{} of {}", s.done, s.whole) });
            tile(ui, w, "Elapsed", exact(s.gone));
        });
        ui.add_space(4.0);
        speed(ui, &l, s.speed, &k.speeds);
        ui.add_space(8.0);

        let mut now: Vec<&str> = Vec::new();
        for n in s.now.iter().map(|n| plain(n)) {
            if !now.contains(&n) {
                now.push(n);
            }
        }
        ui.label(RichText::new(if now.is_empty() { k.said.clone() } else { format!("Now: {}", now.join(", ")) }).color(l.dim));
        ui.add_space(10.0);
        match self.asked {
            None => {
                if ui.button("Stop").clicked() {
                    self.asked = Some(false);
                }
            }
            Some(close) => {
                ui.label("Stop now? Finished steps are kept; those running begin again next time.");
                ui.horizontal(|ui| {
                    if ui.button(if close { "Stop and close" } else { "Stop" }).clicked() {
                        self.cooker.stop();
                        self.asked = None;
                        if close {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    if ui.button("Keep going").clicked() {
                        self.asked = None;
                    }
                });
            }
        }
    }
}

/// A long path by its drive and its end, which tells the most.
fn ending(path: &str) -> String {
    let n = path.chars().count();
    match path.char_indices().skip(n.saturating_sub(50)).find(|(_, c)| *c == '\\') {
        Some((i, _)) if n > 58 => format!("{}\\...{}", path.split('\\').next().unwrap_or_default(), &path[i..]),
        _ => path.to_string(),
    }
}

fn first_up(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// A name, a word beside it, its value under them (the whole on hover), a button.
fn row(ui: &mut Ui, name: &str, value: &str, under: &str, button: &str, mut then: impl FnMut()) {
    let l = look(ui);
    egui::Frame::new().fill(l.card).stroke(Stroke::new(1.0, l.line)).corner_radius(8).inner_margin(12).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(button).clicked() {
                    then();
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.label(RichText::new(if under.is_empty() { name.to_string() } else { format!("{name}  ·  {under}") }).size(13.0).color(l.dim));
                    ui.add(egui::Label::new(ending(value)).truncate()).on_hover_text(value);
                });
            });
        });
    });
}

fn wide(ui: &mut Ui, label: &str, first: bool) -> bool {
    let l = look(ui);
    let text = RichText::new(label).size(17.0);
    let button = if first { egui::Button::new(text.color(l.on)).fill(l.accent).stroke(Stroke::NONE) } else { egui::Button::new(text) };
    ui.add_sized(Vec2::new(ui.available_width(), 42.0), button).clicked()
}

fn tile(ui: &mut Ui, width: f32, name: &str, value: String) {
    let l = look(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 58.0), Sense::hover());
    let p = ui.painter();
    p.rect(r, 8.0, l.card, Stroke::new(1.0, l.line), egui::StrokeKind::Inside);
    p.text(r.min + Vec2::new(12.0, 8.0), Align2::LEFT_TOP, name, FontId::proportional(13.0), l.dim);
    // A long one ("1.2 GB of 5.3 GB") in smaller letters.
    let fits = |s: f32| p.layout_no_wrap(value.clone(), FontId::proportional(s), l.text);
    let mut g = fits(17.0);
    if g.size().x > width - 20.0 {
        g = fits((17.0 * (width - 20.0) / g.size().x).max(10.0));
    }
    p.galley(Pos2::new(r.min.x + 12.0, r.max.y - 9.0 - g.size().y), g, l.text);
}

/// The speed now, and how it was: one line, its highest named.
fn speed(ui: &mut Ui, l: &Look, now: f64, all: &[f32]) {
    let (r, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 112.0), Sense::hover());
    let p = ui.painter();
    p.rect(r, 8.0, l.card, Stroke::new(1.0, l.line), egui::StrokeKind::Inside);
    let rate = |v: f64| format!("{:.0} MB/s", v / 1e6);
    p.text(r.min + Vec2::new(12.0, 8.0), Align2::LEFT_TOP, "Speed (read and written)", FontId::proportional(13.0), l.dim);
    p.text(Pos2::new(r.max.x - 12.0, r.min.y + 6.0), Align2::RIGHT_TOP, rate(now), FontId::proportional(20.0), l.text);
    let plot = egui::Rect::from_min_max(r.min + Vec2::new(12.0, 40.0), r.max - Vec2::new(12.0, 12.0));
    p.line_segment([plot.left_bottom(), plot.right_bottom()], Stroke::new(1.0, l.line));
    let top = all.iter().copied().fold(1e6, f32::max);
    if all.len() < 2 {
        return;
    }
    let at = |i: usize| Pos2::new(plot.min.x + plot.width() * i as f32 / (all.len() - 1) as f32, plot.max.y - plot.height() * all[i] / top);
    p.add(egui::Shape::line((0..all.len()).map(at).collect(), Stroke::new(2.0, l.accent)));
    if let Some(x) = response.hover_pos().map(|h| h.x) {
        let i = (((x - plot.min.x) / plot.width()).clamp(0.0, 1.0) * (all.len() - 1) as f32).round() as usize;
        let q = at(i);
        p.line_segment([Pos2::new(q.x, plot.min.y), Pos2::new(q.x, plot.max.y)], Stroke::new(1.0, l.dim));
        p.circle(q, 4.0, l.accent, Stroke::new(2.0, l.card));
        response.on_hover_text_at_pointer(rate(all[i] as f64));
    }
}

/// The window's picture: a ring three quarters full.
fn icon() -> egui::IconData {
    let n = 64;
    let mut rgba = Vec::with_capacity(n * n * 4);
    for i in 0..n * n {
        let (x, y) = ((i % n) as f32 - 31.5, (i / n) as f32 - 31.5);
        let r = x.hypot(y);
        let edge = (r - 15.0).min(30.0 - r).clamp(0.0, 1.0);
        let color = if x < 0.0 && y < 0.0 { c(0x8a8478) } else { DARK.accent };
        rgba.extend([color.r(), color.g(), color.b(), (edge * 255.0) as u8]);
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

fn main() -> eframe::Result {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    let view = egui::ViewportBuilder::default().with_inner_size([600.0, 560.0]).with_min_inner_size([480.0, 420.0]).with_icon(icon());
    let mut options = eframe::NativeOptions { viewport: view, centered: true, ..Default::default() };
    // (Not the strong graphics card of a laptop that has two.)
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(new) = &mut options.wgpu_options.wgpu_setup {
        new.power_preference = wgpu::PowerPreference::LowPower;
    }
    let shown = eframe::run_native("Fallout: New Vegas Cooker", options, Box::new(|cc| {
        dress(&cc.egui_ctx);
        let mut cooker = Cooker::new(here, given);
        cooker.look(None);
        Ok(Box::new(App { cooker, asked: None, was_busy: false }))
    }));
    if let Err(e) = &shown {
        let text = format!("This PC cannot draw the cooker's window ({e}).\n\nnvv-cooker.exe in the same folder does the same in plain text: double-click it.");
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Fallout: New Vegas Cooker").set_description(text).show();
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_keeps_its_end() {
        assert_eq!(ending("D:\\cooked"), "D:\\cooked");
        assert_eq!(ending("C:\\Program Files (x86)\\Steam\\steamapps\\common\\Fallout New Vegas enplczru\\Data"), "C:\\...\\steamapps\\common\\Fallout New Vegas enplczru\\Data");
    }

    #[test]
    fn times_are_said_as_people_say_them() {
        assert_eq!([about(20.0), about(100.0), about(761.0), about(4000.0)], ["less than a minute", "about 2 min", "about 13 min", "about 1 h 05 min"]);
        assert_eq!([exact(9.0), exact(761.0), exact(3700.0)], ["9 s", "12 min 41 s", "1 h 01 min"]);
    }
}
