// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
//! The original program's own interface words, by the game setting that holds them. The
//! masters leave most of them to the executable, so an untranslated copy has none (the
//! English given here shows); a translated copy brings them as GMST records in its plugin
//! [observed: the Russian `FalloutNV_lang.esp`, `sLevelUpTitleText`, `sDone`, ...].

use fnv_game::Game;
use fnv_sim::FormId;

/// The text of the string setting `key` in this load order, else `english`.
pub fn word(g: &Game, key: &str, english: &str) -> String {
    match g.world.setting_value(key) {
        Some(fnv_sim::settings::Setting::Str(s)) if !s.trim().is_empty() => s.clone(),
        _ => english.to_string(),
    }
}

/// The name the player reads for `id`, a form or a placed reference (TESForm::GetFullName, as
/// Actor::ConditionModifiedCallback @fnv 0x008b9240 names the one hit): the player's own, the
/// base's, or that of the template or leveled pick the base takes its data from (the ghouls and
/// raiders placed as `Lvl...` have none themselves). Never an editor ID or a number, which is
/// what `GameData::name` gives.
pub fn shown_name(g: &Game, id: FormId) -> Option<String> {
    if id == FormId::PLAYER_REF {
        if let Some(n) = g.player.name.clone().filter(|n| !n.trim().is_empty()) {
            return Some(n);
        }
    }
    let named = |x: FormId| g.forms.saved_names.get(&x).or_else(|| g.data.full_names.get(&g.unclone(x))).filter(|n| !n.trim().is_empty()).map(|n| n.trim().to_string());
    let base = g.world.peek(id).map_or(id, |s| s.base);
    let source = || g.data.template_source_at(base, id, g.leveled_at(id), |d| d.template_base).and_then(|(b, _)| named(b));
    named(base).or_else(source)
}

/// "<who> <what>" for a corner message; what alone when the one it is about has no name.
pub fn about(g: &Game, who: FormId, what: &str) -> String {
    let what = what.split_whitespace().collect::<Vec<_>>().join(" ");
    shown_name(g, who).map_or(what.clone(), |n| format!("{n} {what}"))
}

/// Whether a line about an item used belongs to the Pip-Boy's own page alone: the original says
/// nothing in the corner of what was put on, taken off, dropped, eaten or injected
/// (InventoryMenu::DoClick @fnv 0x00780140). Kept there they came up one after another once the
/// Pip-Boy was closed.
pub fn page_only(line: &str) -> bool {
    ["{Equipped %s|", "{Took off %s|", "{Dropped %s|", "{Used} "].iter().any(|s| line.starts_with(s)) || line.contains(": {healing over time}") || line.ends_with(" {HP}")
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

    #[test]
    fn what_was_worn_or_eaten_stays_on_the_pip_boys_page() {
        for l in ["{Equipped %s|Leather Armor}", "{Took off %s|9mm Pistol}", "{Dropped %s|Tin Can (3)}", "{Used} Jet", "Stimpak: {healing over time} (6)", "Nuka-Cola: +12 {HP}"] {
            assert!(page_only(l), "{l}");
        }
        for l in ["Broken equipment cannot be used.", "Guns increased by 3", "{%s: poisoned with %s|Machete|Bleak Venom}", "{Stimpak}: 0"] {
            assert!(!page_only(l), "{l}");
        }
    }
}
