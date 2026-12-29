// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The window itself, of Windows' own controls: it is there at once, works by keyboard and screen reader, and needs
//! no graphics driver. The buttons and the list are drawn here, in the player's light or dark theme.
//!
//! Setting a control calls this window back before it returns, so nothing is borrowed across a call to Windows: the
//! cooker ([`COOKER`]) and what is on the screen ([`SCREEN`]) are each borrowed for a moment alone.

use crate::cooker::{self, Cooker};
use crate::{find_game, view, Act, Tone, View};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Console::AttachConsole;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The colours of one theme (0xBBGGRR).
#[derive(Clone, Copy)]
struct Look {
    back: u32,
    card: u32,
    line: u32,
    text: u32,
    dim: u32,
    accent: u32,
    /// Text on the accent.
    on: u32,
    good: u32,
    bad: u32,
}

const fn c(rgb: u32) -> u32 {
    (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16
}

const DARK: Look = Look { back: c(0x161513), card: c(0x2a2723), line: c(0x45413a), text: c(0xf2eee6), dim: c(0xb3aca0), accent: c(0xf0a63c), on: c(0x1c1508), good: c(0x6cc287), bad: c(0xf08070) };
const LIGHT: Look = Look { back: c(0xf8f6f2), card: c(0xffffff), line: c(0xcfc9bd), text: c(0x23201b), dim: c(0x5f594f), accent: c(0xa85f00), on: c(0xffffff), good: c(0x23713e), bad: c(0xb3362a) };

/// The controls, by their numbers.
const HEAD: i32 = 100;
const TEXT: i32 = 101;
const PLACE: [i32; 2] = [110, 120]; // the name, +1 the path, +2 its button
const GAMEOS: i32 = 130;
const MODS: i32 = 140;
const MODS_FOLDER: i32 = 141;
const LIST: i32 = 142;
const UP: i32 = 143;
const DOWN: i32 = 144;
const NOTE: i32 = 145;
const MAIN: i32 = 150;
const MORE: i32 = 160;
const MORES: i32 = 4;
const LICENCE: i32 = 170;

/// How a line of text is drawn (SS_NOPREFIX | SS_EDITCONTROL; a path cut in its middle: SS_PATHELLIPSIS).
const LABEL: u32 = 0x80 | 0x2000;
const PATH: u32 = 0x80 | 0x8000;

const WIDTH: i32 = 560;
const EDGE: i32 = 24;

struct Screen {
    window: HWND,
    look: Look,
    /// Text, small, strong, head.
    fonts: [HFONT; 4],
    dpi: i32,
    shown: Option<View>,
    /// Where the bar is.
    bar: RECT,
    /// "Stop?" is asked, or a folder chosen: the window waits for that alone.
    asking: bool,
}

thread_local! {
    static COOKER: RefCell<Option<Cooker>> = const { RefCell::new(None) };
    static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
}

fn cook<T>(f: impl FnOnce(&mut Cooker) -> T) -> Option<T> {
    COOKER.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

fn screen<T>(f: impl FnOnce(&mut Screen) -> T) -> Option<T> {
    SCREEN.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Text in the terminal this was started from.
pub fn terminal() {
    // SAFETY: no pointers; without a terminal (the window starts it so) it does nothing.
    unsafe { AttachConsole(u32::MAX) };
}

fn dark() -> bool {
    let (key, name) = (wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), wide("AppsUseLightTheme"));
    let (mut light, mut size) = (1u32, 4u32);
    // SAFETY: zero-ended names, and room for the one number asked for.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&raw mut light).cast(), &mut size) };
    light == 0
}

fn fonts(dpi: i32) -> [HFONT; 4] {
    let name = wide("Segoe UI");
    // SAFETY: a zero-ended name; every other value is a number.
    [(15, 400), (13, 400), (17, 600), (27, 400)].map(|(size, weight)| unsafe { CreateFontW(-size * dpi / 96, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET.into(), 0, 0, CLEARTYPE_QUALITY.into(), 0, name.as_ptr()) })
}

fn item(id: i32) -> HWND {
    screen(|s| s.window).map_or(null_mut(), |w| unsafe { GetDlgItem(w, id) })
}

fn say(id: i32, text: &str) {
    let h = item(id);
    // SAFETY: a control of ours, a zero-ended text.
    unsafe {
        let mut had = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        GetWindowTextW(h, had.as_mut_ptr(), had.len() as i32);
        let new = wide(text);
        if had != new {
            SetWindowTextW(h, new.as_ptr());
            InvalidateRect(h, null(), 1);
        }
    }
}

/// How high `text` stands in `width`.
fn height(font: HFONT, text: &str, width: i32) -> i32 {
    let text = wide(text);
    let mut r = RECT { left: 0, top: 0, right: width, bottom: 0 };
    // SAFETY: the screen's own surface, given back.
    unsafe {
        let dc = GetDC(null_mut());
        let old = SelectObject(dc, font);
        DrawTextW(dc, text.as_ptr(), -1, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL);
        SelectObject(dc, old);
        ReleaseDC(null_mut(), dc);
    }
    r.bottom
}

fn text_width(font: HFONT, text: &str) -> i32 {
    let text = wide(text);
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: as above.
    unsafe {
        let dc = GetDC(null_mut());
        let old = SelectObject(dc, font);
        DrawTextW(dc, text.as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
        ReleaseDC(null_mut(), dc);
    }
    r.right
}

/// Puts what the cooker says on the screen, where it changed.
fn refresh() {
    let Some(v) = cook(|k| {
        k.listen();
        view(k)
    }) else { return };
    let Some((window, was, fonts, dpi)) = screen(|s| (s.window, s.shown.clone(), s.fonts, s.dpi)) else { return };
    if was.as_ref() == Some(&v) {
        return;
    }
    let cooked = was.as_ref().is_some_and(|w| w.bar.is_some()) && v.bar.is_none();
    if was.as_ref().is_none_or(|w| w.title != v.title) {
        let t = wide(&v.title);
        // SAFETY: our window, a zero-ended text.
        unsafe { SetWindowTextW(window, t.as_ptr()) };
    }
    screen(|s| s.shown = Some(v.clone()));
    say(HEAD, &v.head);
    say(TEXT, &v.text);
    if let Some(p) = &v.places {
        for (i, (path, beside)) in p.iter().enumerate() {
            let name = ["Game", "Folder for the Vita"][i];
            say(PLACE[i], &if beside.is_empty() { name.to_string() } else { format!("{name}  \u{b7}  {beside}") });
            say(PLACE[i] + 1, if path.is_empty() { "Not found yet" } else { path });
        }
        say(MODS, if v.mods.is_empty() { "Mods: none. To add some, drop them on this window." } else { "Mods (a lower one wins)" });
        say(NOTE, &v.note);
        if was.as_ref().is_none_or(|w| w.mods != v.mods) {
            let list = item(LIST);
            // SAFETY: a list of ours; its rows are drawn from the view, each has its name for a screen reader.
            unsafe {
                let at = SendMessageW(list, LB_GETCURSEL, 0, 0);
                SendMessageW(list, LB_RESETCONTENT, 0, 0);
                for (_, name) in &v.mods {
                    let n = wide(name);
                    SendMessageW(list, LB_ADDSTRING, 0, n.as_ptr() as isize);
                }
                SendMessageW(list, LB_SETCURSEL, at.max(0) as usize, 0);
            }
        }
    }
    if let Some((_, label)) = &v.main {
        say(MAIN, label);
    }
    for i in 0..MORES {
        say(MORE + i, v.more.get(i as usize).map_or("", |m| &m.1));
    }
    arrange(window, &v, fonts, dpi, was.is_none());
    if cooked {
        // It is over: blinks in the taskbar when the player is elsewhere.
        let mut f = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: window, dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG, uCount: 5, dwTimeout: 0 };
        // SAFETY: the structure has its size.
        unsafe { FlashWindowEx(&mut f) };
    }
}

/// Every control in its place, one under the other; the window as high as they need.
fn arrange(window: HWND, v: &View, fonts: [HFONT; 4], dpi: i32, first: bool) {
    let p = |n: i32| n * dpi / 96;
    let (left, wide) = (p(EDGE), p(WIDTH - 2 * EDGE));
    let mut at: Vec<(i32, Option<RECT>)> = Vec::new();
    let mut y = p(18);
    let mut put = |id: i32, x: i32, y: i32, w: i32, h: i32| at.push((id, Some(RECT { left: x, top: y, right: w, bottom: h })));
    let hidden = |at: &mut Vec<(i32, Option<RECT>)>, ids: &[i32]| at.extend(ids.iter().map(|i| (*i, None)));
    put(HEAD, left, y, wide, p(38));
    y += p(42);
    let text = if v.text.is_empty() { 0 } else { height(fonts[0], &v.text, wide) + p(2) };
    // (A long story is cut: the log has all of it.)
    let text = text.min(p(190));
    put(TEXT, left, y, wide, text);
    y += text + p(12);
    let mut bar = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if v.bar.is_some() {
        bar = RECT { left, top: y, right: left + wide, bottom: y + p(12) };
        y += p(28);
    }
    let button = p(92);
    if v.places.is_some() {
        for id in PLACE {
            put(id, left, y, wide - button - p(12), p(18));
            put(id + 1, left, y + p(18), wide - button - p(12), p(22));
            put(id + 2, left + wide - button, y + p(4), button, p(32));
            y += p(50);
        }
        put(GAMEOS, left, y, wide, p(26));
        y += p(34);
        let b = p(126);
        put(MODS, left, y + p(6), wide - b - p(12), p(20));
        put(MODS_FOLDER, left + wide - b, y, b, p(32));
        y += p(38);
        if v.mods.is_empty() {
            hidden(&mut at, &[LIST, UP, DOWN]);
        } else {
            let h = p(26) * (v.mods.len() as i32).min(5) + 2;
            let several = v.mods.len() > 1;
            at.push((LIST, Some(RECT { left, top: y, right: wide - if several { p(84) } else { 0 }, bottom: h })));
            for (i, id) in [UP, DOWN].into_iter().enumerate() {
                let x = left + wide - p(76) + p(40) * i as i32;
                at.push((id, several.then_some(RECT { left: x, top: y, right: p(36), bottom: p(26) })));
            }
            y += h + p(8);
        }
        let h = if v.note.is_empty() { 0 } else { height(fonts[1], &v.note, wide) + p(2) };
        at.push((NOTE, (h > 0).then_some(RECT { left, top: y, right: wide, bottom: h })));
        y += h + p(10);
    } else {
        let mut all = vec![GAMEOS, MODS, MODS_FOLDER, LIST, UP, DOWN, NOTE];
        all.extend(PLACE.iter().flat_map(|i| [*i, i + 1, i + 2]));
        hidden(&mut at, &all);
    }
    match &v.main {
        Some(_) => {
            at.push((MAIN, Some(RECT { left, top: y, right: wide, bottom: p(46) })));
            y += p(56);
        }
        None => at.push((MAIN, None)),
    }
    let mut x = left;
    for i in 0..MORES {
        let Some((_, label)) = v.more.get(i as usize) else {
            at.push((MORE + i, None));
            continue;
        };
        let w = text_width(fonts[0], label) + p(28);
        if x > left && x + w > left + wide {
            (x, y) = (left, y + p(40));
        }
        at.push((MORE + i, Some(RECT { left: x, top: y, right: w, bottom: p(32) })));
        x += w + p(8);
    }
    if !v.more.is_empty() {
        y += p(42);
    }
    let w = text_width(fonts[1], "Free software: licence and source") + p(8);
    let quiet = v.places.is_some();
    at.push((LICENCE, quiet.then_some(RECT { left: left + wide - w, top: y, right: w, bottom: p(22) })));
    y += if quiet { p(34) } else { p(14) };

    screen(|s| s.bar = bar);
    // SAFETY: windows of ours and numbers.
    unsafe {
        for (id, r) in at {
            let h = GetDlgItem(window, id);
            match r {
                Some(r) => {
                    SetWindowPos(h, null_mut(), r.left, r.top, r.right, r.bottom, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    let on = !v.still && !(id == UP || id == DOWN) || !v.still && v.mods.len() > 1;
                    let had = IsWindowEnabled(h) != 0;
                    if id >= GAMEOS && id != MODS && id != NOTE || id == PLACE[0] + 2 || id == PLACE[1] + 2 {
                        if had != on {
                            EnableWindow(h, on.into());
                        }
                    }
                }
                None => {
                    ShowWindow(h, SW_HIDE);
                }
            }
        }
        let mut r = RECT { left: 0, top: 0, right: p(WIDTH), bottom: y };
        AdjustWindowRectExForDpi(&mut r, STYLE, 0, 0, dpi as u32);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let mut now = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(window, &mut now);
        if first {
            // In the middle of the screen the mouse is on.
            let mut mouse = POINT { x: 0, y: 0 };
            GetCursorPos(&mut mouse);
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
            GetMonitorInfoW(MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST), &mut m);
            let a = m.rcWork;
            SetWindowPos(window, null_mut(), (a.left + a.right - w) / 2, a.top + (a.bottom - a.top - h).max(0) / 3, w, h, SWP_NOZORDER);
        } else if (now.right - now.left, now.bottom - now.top) != (w, h) {
            // Never past the lower edge of the screen.
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
            GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut m);
            let top = if now.top + h > m.rcWork.bottom { (m.rcWork.bottom - h).max(m.rcWork.top) } else { now.top };
            SetWindowPos(window, null_mut(), now.left, top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        // Keys work at once: the next step has them (never taken from another control the player is in).
        let focus = GetFocus();
        if focus.is_null() || focus == window || IsWindowVisible(focus) == 0 || IsWindowEnabled(focus) == 0 {
            if v.main.is_some() && !v.still && GetForegroundWindow() == window {
                SetFocus(GetDlgItem(window, MAIN));
            }
        }
        InvalidateRect(window, null(), 0);
        for id in [MAIN, GAMEOS] {
            InvalidateRect(GetDlgItem(window, id), null(), 0);
        }
    }
}

const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

/// Asks yes or no; what runs meanwhile is only listened to.
fn ask(text: &str, buttons: u32) -> bool {
    let Some(window) = screen(|s| {
        s.asking = true;
        s.window
    }) else { return false };
    let (t, title) = (wide(text), wide("Fallout: New Vegas Cooker"));
    // SAFETY: zero-ended texts, our window.
    let said = unsafe { MessageBoxW(window, t.as_ptr(), title.as_ptr(), buttons) };
    screen(|s| s.asking = false);
    said == IDYES
}

fn folder(title: &str, from: Option<PathBuf>) -> Option<PathBuf> {
    let window = screen(|s| {
        s.asking = true;
        s.window
    })?;
    // SAFETY: our window: it takes no clicks while a folder is chosen.
    unsafe { EnableWindow(window, 0) };
    let mut d = rfd::FileDialog::new().set_title(title);
    if let Some(f) = from.filter(|f| f.is_dir()) {
        d = d.set_directory(f);
    }
    let got = d.pick_folder();
    unsafe {
        EnableWindow(window, 1);
        SetForegroundWindow(window);
    }
    screen(|s| s.asking = false);
    got
}

/// The cook is stopped if the player means it. Whether nothing cooks now.
fn stop() -> bool {
    if !cook(|k| k.busy()).unwrap_or(false) {
        return true;
    }
    if !ask("Stop now?\n\nWhat is finished is kept. Next time it goes on from there.", MB_YESNO | MB_ICONQUESTION) {
        return false;
    }
    cook(|k| {
        // (It may have ended while the question stood.)
        if k.busy() {
            k.stop();
        }
    });
    true
}

fn act(a: Act) {
    match a {
        Act::Cook => drop(cook(|k| k.cook(false, &[]))),
        Act::Mods => drop(cook(|k| k.cook_mods())),
        Act::Anew => {
            if ask("Cook the game anew?\n\nThe finished data in the folder is of another copy of the game. It will be replaced.", MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) {
                cook(|k| k.cook(false, &["--new-game"]));
            }
        }
        Act::ModsFolder => {
            if let Some(p) = cook(|k| k.mods_dir()) {
                cooker::show(&p);
            }
        }
        Act::Copy => drop(cook(|k| k.cook(true, &[]))),
        Act::Update => drop(cook(|k| k.cook(false, &["--update-game"]))),
        Act::Unpack => drop(cook(|k| k.unpack())),
        Act::Open => {
            if let Some(p) = cook(|k| k.to_copy()) {
                cooker::reveal(&p);
            }
        }
        Act::Log => {
            if let Some(p) = cook(|k| k.out.join("cook-log.txt")) {
                cooker::show(&p);
            }
        }
        Act::Game => {
            let from = cook(|k| PathBuf::from(&k.game));
            if let Some(p) = folder("The folder of Fallout: New Vegas", from) {
                cook(|k| k.look(Some(&p)));
            }
        }
        Act::Place => {
            let from = cook(|k| k.out.parent().map(PathBuf::from)).flatten();
            if let Some(p) = folder("Where the folder for the Vita is made", from) {
                cook(|k| k.save_to(&p));
            }
        }
        Act::Stop => {
            if cook(|k| k.unpacking).unwrap_or(false) {
                cook(|k| k.stop());
            } else {
                stop();
            }
        }
    }
    refresh();
}

fn command(id: i32, what: u32) {
    match id {
        MAIN => {
            if let Some(a) = screen(|s| s.shown.as_ref().and_then(|v| v.main.as_ref().map(|m| m.0))).flatten() {
                act(a);
            }
        }
        i if (MORE..MORE + MORES).contains(&i) => {
            if let Some(a) = screen(|s| s.shown.as_ref().and_then(|v| v.more.get((i - MORE) as usize).map(|m| m.0))).flatten() {
                act(a);
            }
        }
        i if i == PLACE[0] + 2 => act(Act::Game),
        i if i == PLACE[1] + 2 => act(Act::Place),
        GAMEOS => {
            cook(|k| k.set_gameos(!k.gameos()));
            refresh();
        }
        MODS_FOLDER => {
            if let Some(p) = cook(|k| k.mods_dir()) {
                cooker::show(&p);
            }
        }
        LIST if what == LBN_DBLCLK => switch(),
        UP | DOWN => {
            // SAFETY: our own list.
            unsafe {
                let list = item(LIST);
                let at = SendMessageW(list, LB_GETCURSEL, 0, 0);
                if at >= 0 && cook(|k| k.shift(at as usize, id == DOWN)).unwrap_or(false) {
                    refresh();
                    SendMessageW(list, LB_SETCURSEL, (if id == DOWN { at + 1 } else { at - 1 }) as usize, 0);
                }
            }
        }
        LICENCE => {
            let text = format!(
                "Fallout: New Vegas Cooker {}\n\nIt makes the Vita's data from your own copy of the game. Nothing of the game comes with it: do not share what it makes.\n\nFree software under the GNU GPL version 3. It is built on New Vitas and NVForever.\nSource: https://github.com/LeZergan/Fallout-New-Vegas-Vita\nNot made by or affiliated with Bethesda Softworks or Microsoft.\n\nShow the licence?",
                env!("CARGO_PKG_VERSION")
            );
            if ask(&text, MB_YESNO | MB_DEFBUTTON2) {
                let at = nvv_cooker::settings_dir().join("LICENSE.txt");
                if std::fs::write(&at, nvv_cooker::licence()).is_ok() {
                    cooker::show(&at);
                }
            }
        }
        _ => {}
    }
}

/// Ticks the mod under the bar, or takes it off.
fn switch() {
    // SAFETY: our own list.
    let at = unsafe { SendMessageW(item(LIST), LB_GETCURSEL, 0, 0) };
    if at >= 0 && !screen(|s| s.shown.as_ref().is_some_and(|v| v.still)).unwrap_or(true) {
        cook(|k| {
            let now = k.mods.get(at as usize).map(|m| m.0);
            if let Some(now) = now {
                k.switch(at as usize, !now);
                k.look(None);
            }
        });
        refresh();
        // SAFETY: as above.
        unsafe { SendMessageW(item(LIST), LB_SETCURSEL, at as usize, 0) };
    }
}

fn fill(dc: HDC, r: &RECT, color: u32) {
    // SAFETY: a brush of our own, given back.
    unsafe {
        let b = CreateSolidBrush(color);
        FillRect(dc, r, b);
        DeleteObject(b);
    }
}

fn rounded(dc: HDC, r: &RECT, by: i32, inside: u32, line: u32, thick: i32) {
    // SAFETY: a pen and a brush of our own, given back once others are chosen.
    unsafe {
        let (b, p) = (CreateSolidBrush(inside), CreatePen(PS_INSIDEFRAME, thick, line));
        let (b0, p0) = (SelectObject(dc, b), SelectObject(dc, p));
        RoundRect(dc, r.left, r.top, r.right, r.bottom, by, by);
        SelectObject(dc, b0);
        SelectObject(dc, p0);
        DeleteObject(b);
        DeleteObject(p);
    }
}

fn write(dc: HDC, font: HFONT, color: u32, text: &str, r: &RECT, how: u32) {
    let (t, mut r) = (wide(text), *r);
    // SAFETY: a zero-ended text, a font that lives as long as the window.
    unsafe {
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        DrawTextW(dc, t.as_ptr(), -1, &mut r, how | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

/// A box, ticked or not, and what it says.
fn tick(dc: HDC, look: &Look, dpi: i32, on: bool, r: &RECT) -> RECT {
    let p = |n: i32| n * dpi / 96;
    let mid = (r.top + r.bottom) / 2;
    let b = RECT { left: r.left + p(2), top: mid - p(9), right: r.left + p(20), bottom: mid + p(9) };
    rounded(dc, &b, p(5), if on { look.accent } else { look.card }, if on { look.accent } else { look.dim }, 1);
    if on {
        // SAFETY: a pen of our own; the points are as many as told.
        unsafe {
            let pen = CreatePen(PS_SOLID, p(2), look.on);
            let old = SelectObject(dc, pen);
            let at = [POINT { x: b.left + p(4), y: mid }, POINT { x: b.left + p(8), y: mid + p(4) }, POINT { x: b.left + p(14), y: mid - p(4) }];
            Polyline(dc, at.as_ptr(), 3);
            SelectObject(dc, old);
            DeleteObject(pen);
        }
    }
    RECT { left: b.right + p(10), ..*r }
}

fn draw(d: &DRAWITEMSTRUCT) {
    let id = d.CtlID as i32;
    let Some((look, fonts, dpi, v)) = screen(|s| (s.look, s.fonts, s.dpi, s.shown.clone().unwrap_or_default())) else { return };
    let p = |n: i32| n * dpi / 96;
    let (r, focus, pressed, off) = (d.rcItem, d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0, d.itemState & ODS_SELECTED != 0, d.itemState & ODS_DISABLED != 0);
    if id == LIST {
        let Some((on, name)) = v.mods.get(d.itemID as usize) else { return fill(d.hDC, &r, look.card) };
        fill(d.hDC, &r, if pressed { look.line } else { look.card });
        let rest = tick(d.hDC, &look, dpi, *on, &RECT { left: r.left + p(4), ..r });
        return write(d.hDC, fonts[0], if *on { look.text } else { look.dim }, name, &rest, DT_LEFT | DT_END_ELLIPSIS);
    }
    let mut text = vec![0u16; 200];
    // SAFETY: the control that asks to be drawn, and room as told.
    let n = unsafe { GetWindowTextW(d.hwndItem, text.as_mut_ptr(), text.len() as i32) } as usize;
    let text = String::from_utf16_lossy(&text[..n]);
    fill(d.hDC, &r, look.back);
    match id {
        GAMEOS => {
            let rest = tick(d.hDC, &look, dpi, v.gameos, &r);
            write(d.hDC, fonts[0], if off { look.dim } else { look.text }, &text, &rest, DT_LEFT | DT_END_ELLIPSIS);
            if focus {
                // SAFETY: the surface given.
                unsafe { DrawFocusRect(d.hDC, &RECT { left: rest.left - p(4), right: rest.left + text_width(fonts[0], &text) + p(4), ..r }) };
            }
        }
        LICENCE => write(d.hDC, fonts[1], if focus || pressed { look.accent } else { look.dim }, &text, &r, DT_RIGHT),
        MAIN => {
            let stop = v.main.as_ref().is_some_and(|m| m.0 == Act::Stop);
            let (inside, on) = if stop || off { (look.card, if off { look.dim } else { look.text }) } else { (look.accent, look.on) };
            rounded(d.hDC, &r, p(10), inside, if focus { look.text } else if stop || off { look.line } else { look.accent }, if focus { p(2) } else { 1 });
            write(d.hDC, fonts[2], on, &text, &if pressed { RECT { top: r.top + p(1), ..r } } else { r }, DT_CENTER);
        }
        _ => {
            rounded(d.hDC, &r, p(8), if pressed { look.line } else { look.card }, if focus { look.accent } else { look.line }, if focus { p(2) } else { 1 });
            write(d.hDC, fonts[0], if off { look.dim } else { look.text }, &text, &r, DT_CENTER);
        }
    }
}

fn paint(window: HWND) {
    // SAFETY: begun and ended as it should be.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(window, &mut ps);
        if let Some((look, bar, part, dpi)) = screen(|s| (s.look, s.bar, s.shown.as_ref().and_then(|v| v.bar), s.dpi)) {
            match part {
                None => fill(dc, &ps.rcPaint, look.back),
                Some(part) => {
                    // The bar is drawn beside the screen first, so that it does not blink.
                    let (w, h) = (bar.right - bar.left, bar.bottom - bar.top);
                    let (mem, map) = (CreateCompatibleDC(dc), CreateCompatibleBitmap(dc, w, h));
                    let old = SelectObject(mem, map);
                    let whole = RECT { left: 0, top: 0, right: w, bottom: h };
                    fill(mem, &whole, look.back);
                    rounded(mem, &whole, h, look.line, look.line, 1);
                    if part > 0.0 {
                        rounded(mem, &RECT { right: ((w as f32 * part.min(1.0)) as i32).max(h), ..whole }, h, look.accent, look.accent, 1);
                    }
                    ExcludeClipRect(dc, bar.left, bar.top, bar.right, bar.bottom);
                    fill(dc, &ps.rcPaint, look.back);
                    SelectClipRgn(dc, null_mut());
                    BitBlt(dc, bar.left, bar.top, w, h, mem, 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    DeleteObject(map);
                    DeleteDC(mem);
                }
            }
            let _ = dpi;
        }
        EndPaint(window, &ps);
    }
}

/// The fonts and colours for the screen the window is on and the player's theme.
fn dress(window: HWND) {
    // SAFETY: our window; the old fonts go once the controls have the new ones.
    unsafe {
        let (dpi, dark) = (GetDpiForWindow(window) as i32, dark());
        let new = fonts(dpi);
        let on = i32::from(dark);
        DwmSetWindowAttribute(window, 20, (&raw const on).cast(), 4); // DWMWA_USE_IMMERSIVE_DARK_MODE
        let theme = wide(if dark { "DarkMode_Explorer" } else { "Explorer" });
        SetWindowTheme(GetDlgItem(window, LIST), theme.as_ptr(), null());
        let old = screen(|s| {
            (s.look, s.dpi) = (if dark { DARK } else { LIGHT }, dpi);
            s.shown = None;
            std::mem::replace(&mut s.fonts, new)
        });
        let mut ids = vec![(HEAD, 3), (TEXT, 0), (MODS, 0), (NOTE, 1), (LIST, 0)];
        ids.extend(PLACE.iter().flat_map(|i| [(*i, 1), (i + 1, 0)]));
        for (id, f) in ids {
            SendMessageW(GetDlgItem(window, id), WM_SETFONT, new[f] as usize, 0);
        }
        SendMessageW(GetDlgItem(window, LIST), LB_SETITEMHEIGHT, 0, (26 * dpi / 96) as isize);
        for f in old.into_iter().flatten().filter(|f| !f.is_null()) {
            DeleteObject(f);
        }
    }
}

fn make_controls(window: HWND) {
    let make = |class: &str, text: &str, style: u32, id: i32| {
        let (class, text) = (wide(class), wide(text));
        // SAFETY: zero-ended names of Windows' own classes; the control goes with its window.
        unsafe { CreateWindowExW(0, class.as_ptr(), text.as_ptr(), WS_CHILD | style, 0, 0, 0, 0, window, id as usize as HMENU, GetModuleHandleW(null()), null()) }
    };
    let (label, path, button) = (LABEL, PATH, BS_OWNERDRAW as u32 | WS_TABSTOP);
    make("STATIC", "", label, HEAD);
    make("STATIC", "", label, TEXT);
    for id in PLACE {
        make("STATIC", "", label, id);
        make("STATIC", "", path, id + 1);
        make("BUTTON", "Change", button, id + 2);
    }
    make("BUTTON", "Sharper textures, for GameOS (about 450 MB more)", button, GAMEOS);
    make("STATIC", "", label, MODS);
    make("BUTTON", "Mods folder", button, MODS_FOLDER);
    make("LISTBOX", "Mods", LBS_OWNERDRAWFIXED as u32 | LBS_HASSTRINGS as u32 | LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32 | WS_VSCROLL | WS_TABSTOP, LIST);
    make("BUTTON", "\u{2191}", button, UP);
    make("BUTTON", "\u{2193}", button, DOWN);
    make("STATIC", "", label, NOTE);
    make("BUTTON", "", button, MAIN);
    for i in 0..MORES {
        make("BUTTON", "", button, MORE + i);
    }
    make("BUTTON", "Free software: licence and source", button, LICENCE);
    // SAFETY: the list is ours; its clicks and keys are looked at first ([`list_proc`]).
    unsafe { SetWindowSubclass(GetDlgItem(window, LIST), Some(list_proc), 1, 0) };
}

/// A click on a mod's box or the space bar ticks it.
unsafe extern "system" fn list_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    let key = m == WM_KEYDOWN && w == VK_SPACE as usize;
    let box_ = m == WM_LBUTTONUP && ((l & 0xFFFF) as i16 as i32) < 30 * screen(|s| s.dpi).unwrap_or(96) / 96;
    let r = unsafe { DefSubclassProc(h, m, w, l) };
    if key || box_ {
        switch();
    }
    r
}

unsafe extern "system" fn proc(window: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: each message brings what Windows says it does.
    unsafe {
        match m {
            WM_PAINT => {
                paint(window);
                0
            }
            WM_ERASEBKGND => 1,
            WM_DRAWITEM => {
                draw(&*(l as *const DRAWITEMSTRUCT));
                1
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
                let id = GetDlgCtrlID(l as HWND);
                let Some((look, tone)) = screen(|s| (s.look, s.shown.as_ref().map(|v| v.tone).unwrap_or_default())) else { return DefWindowProcW(window, m, w, l) };
                let color = match id {
                    HEAD => match tone {
                        Tone::Plain => look.text,
                        Tone::Good => look.good,
                        Tone::Bad => look.bad,
                    },
                    i if i == PLACE[0] + 1 || i == PLACE[1] + 1 => look.text,
                    TEXT if tone == Tone::Bad => look.text,
                    _ => look.dim,
                };
                let back = if m == WM_CTLCOLORLISTBOX { look.card } else { look.back };
                SetTextColor(w as HDC, color);
                SetBkColor(w as HDC, back);
                SetDCBrushColor(w as HDC, back);
                GetStockObject(DC_BRUSH) as LRESULT
            }
            WM_COMMAND => {
                command((w & 0xFFFF) as i32, (w >> 16 & 0xFFFF) as u32);
                0
            }
            // A drive came or went, the Vita's maybe: looked for once it is there.
            WM_DEVICECHANGE => {
                SetTimer(window, 2, 1500, None);
                1
            }
            WM_TIMER if w == 2 => {
                KillTimer(window, 2);
                cook(|k| k.look_again());
                0
            }
            WM_TIMER => {
                refresh();
                0
            }
            WM_ACTIVATE => {
                if w & 0xFFFF != 0 && !screen(|s| s.asking).unwrap_or(true) {
                    // What the player did in the folders meanwhile, or a Vita just connected.
                    cook(|k| k.look_again());
                    if GetFocus().is_null() {
                        SetFocus(GetDlgItem(window, MAIN));
                    }
                }
                DefWindowProcW(window, m, w, l)
            }
            WM_DROPFILES => {
                let drop = w as HDROP;
                let files: Vec<PathBuf> = (0..DragQueryFileW(drop, u32::MAX, null_mut(), 0))
                    .map(|i| {
                        let mut name = vec![0u16; DragQueryFileW(drop, i, null_mut(), 0) as usize + 1];
                        DragQueryFileW(drop, i, name.as_mut_ptr(), name.len() as u32);
                        name.pop();
                        PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&name))
                    })
                    .collect();
                DragFinish(drop);
                if !cook(|k| k.busy()).unwrap_or(true) {
                    match files.iter().find(|p| find_game(p)) {
                        Some(g) => drop_game(g.clone()),
                        None => drop_mods(files),
                    }
                    refresh();
                }
                0
            }
            WM_SETTINGCHANGE => {
                dress(window);
                refresh();
                0
            }
            WM_DPICHANGED => {
                let r = &*(l as *const RECT);
                SetWindowPos(window, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                dress(window);
                screen(|s| s.shown = Some(View::default()));
                refresh();
                0
            }
            WM_CLOSE => {
                if screen(|s| s.asking).unwrap_or(false) || !stop() {
                    return 0;
                }
                DestroyWindow(window);
                0
            }
            WM_DESTROY => {
                // Looking or unpacking: it ends with the window.
                let cooker = COOKER.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.take()));
                drop(cooker);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(window, m, w, l),
        }
    }
}

fn drop_game(p: PathBuf) {
    cook(|k| k.look(Some(&p)));
}

fn drop_mods(files: Vec<PathBuf>) {
    cook(|k| k.add_mods(files));
}

pub fn run(cooker: Cooker) {
    COOKER.with(|c| *c.borrow_mut() = Some(cooker));
    // SAFETY: the usual making of a window; names are zero-ended and live through each call.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let me = GetModuleHandleW(null());
        let (class, title) = (wide("FalloutNewVegasCooker"), wide("Fallout: New Vegas Cooker"));
        let icon = |n: SYSTEM_METRICS_INDEX| LoadImageW(me, 1 as *const u16, IMAGE_ICON, GetSystemMetrics(n), GetSystemMetrics(n), LR_SHARED);
        let of = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: me, hIcon: icon(SM_CXICON), hIconSm: icon(SM_CXSMICON), hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassExW(&of);
        let window = CreateWindowExW(WS_EX_CONTROLPARENT, class.as_ptr(), title.as_ptr(), STYLE, CW_USEDEFAULT, 0, 600, 300, null_mut(), null_mut(), me, null());
        if window.is_null() {
            let t = wide("The cooker's window could not be opened. Close some programs and try again.");
            MessageBoxW(null_mut(), t.as_ptr(), title.as_ptr(), MB_ICONERROR);
            return;
        }
        make_controls(window);
        let none = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        SCREEN.with(|s| *s.borrow_mut() = Some(Screen { window, look: LIGHT, fonts: [null_mut(); 4], dpi: 96, shown: None, bar: none, asking: false }));
        dress(window);
        DragAcceptFiles(window, 1);
        cook(|k| k.look(None));
        refresh();
        ShowWindow(window, SW_SHOW);
        SetTimer(window, 1, 200, None);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            // Enter presses the button that has the keys, as anywhere.
            if m.message == WM_KEYDOWN && m.wParam == VK_RETURN as usize && GetParent(m.hwnd) == window && GetDlgCtrlID(m.hwnd) != LIST {
                SendMessageW(m.hwnd, BM_CLICK, 0, 0);
                continue;
            }
            if IsDialogMessageW(window, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
