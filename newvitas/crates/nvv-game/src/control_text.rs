//! The control codes in the game's texts (`&sUActnJump;`, `&-sUActnForward;`, `&sKBF;`…)
//! written as the Vita's controls.
//!
//! The original writes the key bound to the control, a code without `-` after the word of
//! `sPCControlsTextPrefix` ("push", in the Russian copy "нажмите") [observed: the setting in
//! FalloutNV.esm and in the Russian plugin; the texts read "To jump, &sUActnJump;."]. Here
//! the key is New Vitas's button hint (`X)`, drawn as the button:
//! `nvv_render::ui::BUTTON_HINTS`), so a translated text keeps no English word: the few
//! words needed come from the game's own settings, English only where they are missing.

/// A control of the Vita as a text names it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    /// A button hint, or a stick's.
    Hint(&'static str),
    /// A direction of the left stick: the setting with its word, and the word in English.
    Stick(&'static str, &'static str),
    /// A direction of the d-pad.
    Pad(&'static str, &'static str),
    /// A finger held on the screen.
    Screen,
}

/// What does the same on the Vita as the original's control, keyboard key, mouse or pad
/// button of code `name` (lower case, without `-`).
fn key(name: &str) -> Option<Key> {
    use Key::*;
    if let Some(action) = name.strip_prefix("suactn") {
        return Some(match action {
            "forward" => Stick("sJoyUp", "UP"),
            "back" => Stick("sJoyDown", "DOWN"),
            "sldleft" | "slideleft" => Stick("sJoyLeft", "LEFT"),
            "sldright" | "slideright" => Stick("sJoyRight", "RIGHT"),
            "run" | "togglerun" | "alwaysrun" => Hint("PAD)"),
            "activate" => Hint("X)"),
            "use" | "attack" => Hint("R)"),
            "block" | "aim" => Hint("L)"),
            "jump" => Hint("/\\)"),
            "rdyitem" | "readyweapon" | "ready" | "reload" => Hint("[])"),
            "crouch" | "sneak" => Pad("sJoyDown", "DOWN"),
            "menumode" | "pipboy" => Hint("O)"),
            "vats" => Hint("TOUCH)"),
            "togglepov" | "pov" => Hint("SELECT)"),
            "wait" | "rest" | "restmenu" => Hint("START)"),
            "quickkeys" | "hotkeys" => Hint("D-PAD)"),
            "grab" => Screen,
            _ => return None,
        });
    }
    Some(match name {
        "sdevicemouse" | "sxbrstick" => Hint("RSTICK)"),
        "sxblstick" => Hint("PAD)"),
        // V.A.T.S.'s help: pick a target, take it back, accept, leave (`crate::vats`).
        "smouseleftbutton" | "sxbabtn" => Hint("X)"),
        "smouserightbutton" | "sxbxbtn" => Hint("[])"),
        "skbe" | "sxbybtn" => Hint("/\\)"),
        "skbspace" | "sxbbbtn" => Hint("O)"),
        // The lockpicking help's Force Lock.
        "skbf" => Hint("[])"),
        "sxbdpad" => Hint("D-PAD)"),
        "sxbdpadup" => Pad("sJoyUp", "UP"),
        "sxbrbumper" => Hint("R)"),
        "sxblbumper" => Hint("L)"),
        _ => return None,
    })
}

/// `text` with its control codes as the Vita's controls; `word` gives the text of a string
/// game setting. Codes of nothing here are left for `Game::expand_codes`.
pub fn vita_controls(text: &str, word: &dyn Fn(&str) -> Option<String>) -> String {
    if !text.contains("&") {
        return text.to_string();
    }
    let word_or = |key: &str, english: &str| word(key).map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).unwrap_or_else(|| english.to_string());
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        let Some((dash, first, len)) = code(&rest[at..]) else {
            out.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
            continue;
        };
        out.push_str(&rest[..at]);
        rest = &rest[at + len..];
        let mut shown = first;
        // The movement keys written one after another are the stick.
        if matches!(first, Key::Stick(..)) {
            while let Some((_, Key::Stick(..), len)) = code(rest) {
                rest = &rest[len..];
                shown = Key::Hint("PAD)");
            }
        }
        let shown = match shown {
            Key::Hint(h) => h.to_string(),
            Key::Stick(key, english) => format!("PAD) {}", word_or(key, english)),
            Key::Pad(key, english) => format!("D-PAD) {}", word_or(key, english)),
            // "press the screen", in the words a translation has for both.
            Key::Screen => match word("sDisplay").filter(|w| !w.trim().is_empty()) {
                Some(screen) => screen.trim().to_lowercase(),
                None => "and hold the screen".to_string(),
            },
        };
        // A hint brings its own bracket: "(X))" would leave one over.
        if out.ends_with('(') && rest.starts_with(')') {
            out.pop();
            rest = &rest[1..];
        }
        if !dash {
            out.push_str(&word_or("sPCControlsTextPrefix", "press"));
            out.push(' ');
        }
        out.push_str(&shown);
    }
    out.push_str(rest);
    // The tutorial's turning, which names the mouse in words: the right stick (the Russian
    // copy's CGTutorialMovement and CGTutorialTest2, FalloutNV_lang.esp).
    out.replace("The mouse turns you", "The right stick turns you").replace("с помощью мыши", "с помощью RSTICK)")
}

/// The control code at the start of `s`: whether it has the `-`, its control, its length.
fn code(s: &str) -> Option<(bool, Key, usize)> {
    let body = s.strip_prefix('&')?;
    let end = body.find(';')?;
    let name = &body[..end];
    let bare = name.strip_prefix('-').unwrap_or(name);
    let key = key(&bare.to_ascii_lowercase())?;
    Some((bare.len() != name.len(), key, end + 2))
}

/// A help page that names the mouse in words and has a twin for a pad: the page, the twin and
/// the twin's codes that are another button on the Pip-Boy here. The limb is changed with SELECT
/// (`crate::pipboy`), an item's slot is asked for with START.
const PAD_PAGES: [(u32, u32, &[(&str, &str)]); 2] = [
    // HelpHealingLimbs, HelpHealingLimbsXBox
    (0x0007_2358, 0x0007_2359, &[("&sXBXBtn;", "SELECT)"), ("&sXBLStick;", "SELECT)")]),
    // HelpHotkeys, HelpHotkeysXBox
    (0x0007_234C, 0x0007_34EE, &[("&sXBRBumper;", "START)")]),
];

/// The message whose words are shown for `message`.
pub fn pad_page(message: u32) -> u32 {
    PAD_PAGES.iter().find(|p| p.0 == message).map_or(message, |p| p.1)
}

/// The words of `message` with this Pip-Boy's buttons for its pad's.
pub fn pad_words(message: u32, text: &str) -> String {
    let mut out = text.to_string();
    for (from, to) in PAD_PAGES.iter().filter(|p| p.1 == message).flat_map(|p| p.2) {
        out = out.replace(from, to);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A help page that names the mouse is shown as its pad's twin, with this Pip-Boy's buttons.
    #[test]
    fn help_of_the_mouse_is_the_pads() {
        assert_eq!(pad_page(0x0007_2358), 0x0007_2359);
        assert_eq!(pad_page(0x0007_2350), 0x0007_2350);
        let t = "then press &sXBXBtn; to switch to Limb mode. Now you can use &sXBLStick; to select a limb, and &sXBABtn; to use a Stimpak";
        assert_eq!(pad_words(0x0007_2359, t), "then press SELECT) to switch to Limb mode. Now you can use SELECT) to select a limb, and &sXBABtn; to use a Stimpak");
        assert_eq!(pad_words(0x0007_2350, t), t);
    }

    fn english(t: &str) -> String {
        vita_controls(t, &|k| (k == "sPCControlsTextPrefix").then(|| "push".to_string()))
    }

    /// The settings of the Russian copy the texts need.
    fn russian(t: &str) -> String {
        vita_controls(t, &|k| {
            Some(
                match k {
                    "sPCControlsTextPrefix" => "нажмите",
                    "sDisplay" => "Экран",
                    "sJoyDown" => "Вниз",
                    "sJoyUp" => "Вверх",
                    _ => return None,
                }
                .to_string(),
            )
        })
    }

    #[test]
    fn a_code_is_the_button_after_the_games_own_word() {
        assert_eq!(english("To jump, &sUActnJump;."), "To jump, push /\\).");
        assert_eq!(russian("Чтобы прыгнуть, &sUActnJump;."), "Чтобы прыгнуть, нажмите /\\).");
        assert_eq!(russian("Нажмите и удерживайте &-sUActnMenumode;, чтобы"), "Нажмите и удерживайте O), чтобы");
        assert_eq!(russian("посмотрите на него и &sUActnGrab;."), "посмотрите на него и нажмите экран.");
        assert_eq!(russian("&-sUActnUse;: Атака"), "R): Атака");
    }

    #[test]
    fn the_movement_keys_in_a_row_are_the_stick() {
        assert_eq!(english("Use &-sUActnForward;&-sUActnSldleft;&-sUActnBack;&-sUActnSldright; to move. The mouse turns you."), "Use PAD) to move. The right stick turns you.");
        assert_eq!(
            english("Для движения используйте &-sUActnForward;&-sUActnSldleft;&-sUActnBack;&-sUActnSldright;. Поворачивайтесь с помощью мыши."),
            "Для движения используйте PAD). Поворачивайтесь с помощью RSTICK)."
        );
        assert_eq!(english("&-sUActnForward;: Move forward"), "PAD) UP: Move forward");
        assert_eq!(russian("(&-sUActnCrouch;), вы"), "D-PAD) Вниз, вы");
    }

    #[test]
    fn no_english_word_is_put_into_a_translation() {
        for code in ["Use", "Block", "Grab", "Jump", "Run", "ToggleRun", "Menumode", "Vats", "Crouch", "Forward", "Back", "Rdyitem", "Togglepov", "Activate"] {
            for dash in ["", "-"] {
                let t = russian(&format!("&{dash}sUActn{code};"));
                // What is left of the hints' own letters.
                let left = ["SELECT)", "TOUCH)", "START)", "D-PAD)", "PAD)", "O)", "X)", "R)", "L)"].iter().fold(t.clone(), |t, h| t.replace(h, ""));
                assert!(!left.chars().any(|c| c.is_ascii_alphabetic()), "{code}: {t}");
            }
        }
    }

    #[test]
    fn other_codes_are_left_as_written() {
        assert_eq!(english("Fish & chips; &PCName; &sUnknown; R&D"), "Fish & chips; &PCName; &sUnknown; R&D");
    }
}
