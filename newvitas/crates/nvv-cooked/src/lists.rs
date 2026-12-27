// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Lists that many steps of a cook add to: the clips' speeds, what sequences change of a look, the size each
//! texture is wanted at. Steps run beside each other, so each writes a part of its own
//! (`_work/lists/<step>/<file>`, the step named by [`ENV`]) and `nvv-cooker` joins them in the order of its list
//! ([`join`]): the same file whichever step ended first, and a step run again takes its old lines with it.
//! A tool run by hand, without the variable, adds to the file itself.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The step a tool runs for.
pub const ENV: &str = "NVV_STEP";
/// Lines there before parts were kept (an older cooker's folder), or the plain game's under a cook of mods.
const BEFORE: &str = "_before";

/// The files joined, each line `<name> <values>`.
const LINES: [&str; 7] = ["actors/clip_speeds.txt", "actors/forward.txt", "actors/bounds.txt", SHINE, WANTED, GLOWS, CUTOUTS];
pub const SHINE: &str = "actors/shine.txt";
/// The light surfaces give off, made from two pictures: `<name> <r> <g> <b> <alpha or -> <picture>|<glow map or ->`.
pub const GLOWS: &str = "textures/glows.txt";
/// The pictures whose clear parts shaped the geometry they are on.
pub const CUTOUTS: &str = "textures/cutouts.txt";
pub const WANTED: &str = "textures/wanted.txt";
pub const LOOKS: &str = "actors/looks.txt";

fn parts(cooked: &Path) -> PathBuf {
    cooked.join("_work").join("lists")
}

/// Adds `text` (whole lines) to the list `file` (its path in the cooked folder).
pub fn add(cooked: &Path, file: &str, text: &str) -> io::Result<()> {
    let step = std::env::var(ENV).ok().filter(|s| !s.is_empty());
    add_as(cooked, file, text, step.as_deref())
}

fn add_as(cooked: &Path, file: &str, text: &str, step: Option<&str>) -> io::Result<()> {
    let to = step.map_or_else(|| cooked.join(file), |s| parts(cooked).join(s).join(file));
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    // In one write: a tool's threads may add side by side.
    std::fs::OpenOptions::new().create(true).append(true).open(to)?.write_all(text.as_bytes())
}

/// Before `step` runs (again): its old lines go.
pub fn begin(cooked: &Path, step: &str) -> io::Result<()> {
    let own = parts(cooked);
    if !own.is_dir() {
        for f in LINES.iter().chain([&LOOKS]) {
            if let Ok(t) = std::fs::read_to_string(cooked.join(f)) {
                add_as(cooked, f, &t, Some(BEFORE))?;
            }
        }
        std::fs::create_dir_all(&own)?;
    }
    for f in LINES.iter().chain([&LOOKS]) {
        match std::fs::remove_file(own.join(step).join(f)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Writes the lists from the parts of `steps`, in their order (a later step's line stands over an earlier one's;
/// of the sizes wanted, the largest). `under`: the plain game's cook the mods cooked here go over.
pub fn join(cooked: &Path, steps: &[&str], under: Option<&Path>) -> io::Result<()> {
    if !parts(cooked).is_dir() {
        return Ok(());
    }
    let texts = |file: &str| -> Vec<String> {
        let below = under.map(|u| u.join(file));
        let own = std::iter::once(&BEFORE).chain(steps).map(|s| parts(cooked).join(s).join(file));
        below.into_iter().chain(own).filter_map(|p| std::fs::read_to_string(p).ok()).collect()
    };
    for f in LINES {
        let texts = texts(f);
        let mut all: BTreeMap<&str, &str> = BTreeMap::new();
        for (name, rest) in texts.iter().flat_map(|t| t.lines()).filter_map(|l| l.split_once(' ')) {
            let size = |v: &str| v.parse::<u32>().unwrap_or(0);
            if f != WANTED || all.get(name).is_none_or(|had| size(had) < size(rest)) {
                all.insert(name, rest);
            }
        }
        if !all.is_empty() {
            write(&cooked.join(f), &all.iter().map(|(n, r)| format!("{n} {r}\n")).collect::<String>())?;
        }
    }
    let mut looks = crate::looks::Looks::default();
    for t in texts(LOOKS) {
        let part = crate::looks::Looks::parse(&t);
        looks.models.extend(part.models);
        looks.clips.extend(part.clips);
    }
    // Only the clips that were cooked (a creature's folder has more).
    let there = |n: &str| [Some(cooked), under].into_iter().flatten().any(|d| crate::texpak::has_actor_file(d, "anims", n));
    looks.clips.retain(|n, _| there(n));
    if !looks.is_empty() {
        write(&cooked.join(LOOKS), &looks.write())?;
    }
    Ok(())
}

fn write(to: &Path, text: &str) -> io::Result<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(to, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_join_the_same_whichever_ended_first() {
        let d = std::env::temp_dir().join(format!("nvv-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("actors")).unwrap();
        std::fs::write(d.join("actors/forward.txt"), "old.nvb 1.00\nboth.nvb 1.00\n").unwrap();
        begin(&d, "b").unwrap();
        begin(&d, "a").unwrap();
        add_as(&d, "actors/forward.txt", "both.nvb 3.00\n", Some("b")).unwrap();
        add_as(&d, "actors/forward.txt", "both.nvb 2.00\nnew.nvb 4.00\n", Some("a")).unwrap();
        add_as(&d, WANTED, "00aa 256\n", Some("a")).unwrap();
        add_as(&d, WANTED, "00aa 64\n00bb 64\n", Some("b")).unwrap();
        join(&d, &["a", "b"], None).unwrap();
        let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
        assert_eq!(read("actors/forward.txt"), "both.nvb 3.00\nnew.nvb 4.00\nold.nvb 1.00\n");
        assert_eq!(read(WANTED), "00aa 256\n00bb 64\n");
        // Run again, `a` has nothing to add now.
        begin(&d, "a").unwrap();
        join(&d, &["a", "b"], None).unwrap();
        assert_eq!(read("actors/forward.txt"), "both.nvb 3.00\nold.nvb 1.00\n");
        std::fs::remove_dir_all(d).unwrap();
    }
}
