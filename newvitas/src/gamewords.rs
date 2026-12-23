// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! The original program's own interface words, by the game setting that holds them. The
//! masters leave most of them to the executable, so an untranslated copy has none (the
//! English given here shows); a translated copy brings them as GMST records in its plugin
//! [observed: the Russian `FalloutNV_lang.esp`, `sLevelUpTitleText`, `sDone`, ...].

use fnv_game::Game;

/// The text of the string setting `key` in this load order, else `english`.
pub fn word(g: &Game, key: &str, english: &str) -> String {
    match g.world.setting_value(key) {
        Some(fnv_sim::settings::Setting::Str(s)) if !s.trim().is_empty() => s.clone(),
        _ => english.to_string(),
    }
}

impl crate::gamelayer::GameLayer {
    /// The game's word for `key`, else `english`.
    pub fn word_of(&self, key: &str, english: &str) -> String {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => said(g, key, english),
            _ => english.to_string(),
        }
    }
}

/// `template` with its `%d`s filled in order.
pub fn counted(template: &str, numbers: &[i32]) -> String {
    let mut out = String::with_capacity(template.len() + 4);
    let mut numbers = numbers.iter();
    let mut rest = template;
    while let Some(at) = rest.find("%d") {
        out.push_str(&rest[..at]);
        if let Some(n) = numbers.next() {
            out.push_str(&n.to_string());
        }
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out
}

/// [`word`] without the space or dash some settings start with (" - добавлено").
pub fn said(g: &Game, key: &str, english: &str) -> String {
    bare(&word(g, key, english)).to_string()
}

fn bare(w: &str) -> &str {
    w.trim().trim_start_matches('-').trim_start()
}

/// An item's line in the corner: "Stimpak (2) added".
pub fn counted_item(name: &str, count: i32, what: &str) -> String {
    if count > 1 { format!("{name} ({count}) {what}") } else { format!("{name} {what}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counted_fills_the_numbers_in_order() {
        assert_eq!(counted("WELCOME TO LEVEL %d", &[3]), "WELCOME TO LEVEL 3");
        assert_eq!(counted("%d/%d", &[1, 2]), "1/2");
        assert_eq!(counted("CHOOSE 1 PERK", &[1]), "CHOOSE 1 PERK");
        assert_eq!(counted("%d of %d", &[1]), "1 of ", "a number missing writes nothing");
    }

    #[test]
    fn an_items_line_takes_the_games_word() {
        assert_eq!(counted_item("Стимулятор", 2, bare(" - добавлено")), "Стимулятор (2) добавлено");
        assert_eq!(counted_item("Stimpak", 1, bare("added")), "Stimpak added");
    }
}
