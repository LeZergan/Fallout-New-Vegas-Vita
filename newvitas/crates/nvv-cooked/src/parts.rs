// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! What a cook is made of: the cooker's steps that made it, and which making of each (`name:2` in
//! the cooker's `steps.txt`). The game reads every cook, an older one too, and says in its log what
//! that one lacks, so that a fault of old data is not looked for in the game. Nothing depends
//! on this list: a cook without it is of a cooker from before it.

use std::collections::BTreeMap;
use std::path::Path;

/// `<step> <making>`, a line each.
pub const FILE: &str = "parts.txt";

pub fn text(parts: &BTreeMap<String, u32>) -> String {
    parts.iter().map(|(n, r)| format!("{n} {r}\n")).collect()
}

pub fn parse(text: &str) -> BTreeMap<String, u32> {
    text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(n, r)| Some((n.to_string(), r.trim().parse().ok()?))).collect()
}

/// The parts of the cook in `cooked`; None: it does not say.
pub fn read(cooked: &Path) -> Option<BTreeMap<String, u32>> {
    crate::files::read_to_string(cooked.join(FILE)).ok().map(|t| parse(&t))
}

/// The steps a cooker with the list `steps` always runs, and their making. (Not those marked `?`,
/// which may fail, nor those for mods or for the player's choice.)
pub fn wanted(steps: &str) -> impl Iterator<Item = (&str, u32)> {
    let named = steps.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', '?'])).filter_map(|l| l.split([' ', '[']).next());
    named.map(|n| n.split_once(':').map_or((n, 1), |(n, r)| (n, r.parse().unwrap_or(1)))).filter(|(n, _)| !["pictures", "finer"].contains(n))
}

/// Of the steps `steps`, those the cook made of `parts` lacks or has an older making of.
pub fn lacking<'a>(parts: &BTreeMap<String, u32>, steps: &'a str) -> Vec<&'a str> {
    wanted(steps).filter(|(n, r)| parts.get(*n).is_none_or(|had| had < r)).map(|(n, _)| n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_cook_says_what_it_lacks() {
        let steps = "# a list\nlogic @logic {data}\nworld:3[logic] nvv-cook\nsoun:2[logic] nvv-actors\npictures[logic] t\n?achievements[logic] t\nnew[*] t\n";
        let old = parse("logic 1\nworld 3\nsoun 1\ngone 4\n");
        assert_eq!(lacking(&old, steps), ["soun", "new"]);
        // One of a later cooker lacks nothing.
        assert!(lacking(&parse("logic 1\nworld 4\nsoun 2\nnew 1\n"), steps).is_empty());
        assert_eq!(parse(&text(&old)), old);
    }
}
