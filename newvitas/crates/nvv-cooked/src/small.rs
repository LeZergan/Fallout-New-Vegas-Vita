// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooked folder's small text files that play asks for one at a time (a weapon's, a
//! worldspace's climate), read once by a worker and kept: some 230 files, 0.7 MiB. On the Vita
//! asking the card whether one is there held the main thread for 77-240 ms, up to 0.8 s where
//! several people took up their weapons together (2026-12-24). Until they are all in memory, and
//! for every other file, the card is asked as before.
//!
//! Read one by one while the first place loads they took 44 s of the first minute. So the last
//! start's are also kept in one file outside the cooked folder ([`recall`]: one read), and the
//! folder is still read after it, what differs replaced and that file made anew ([`keep`]).

use crate::files;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

/// The most kept, and the largest one file may be.
const MOST: u64 = 2 << 20;
const LARGEST: u64 = 256 << 10;
/// What is kept: a folder's `.txt` files whose name begins so.
const KEPT: [(&str, &str); 4] = [("weapon", ""), ("sky", "climate_"), ("", crate::worlds::DISTANT_FILE), ("", files::PLUGINS_FILE)];

#[derive(PartialEq)]
struct Small {
    files: HashMap<(usize, Box<str>), Arc<str>>,
    /// Which of [`KEPT`] were read whole: a file not among them is not on the card either.
    whole: [bool; KEPT.len()],
}

static SMALL: RwLock<Option<Small>> = RwLock::new(None);
const MAGIC: &[u8; 4] = b"NVSM";

fn kind(sub: &str, name: &str) -> Option<usize> {
    KEPT.iter().position(|(s, begins)| *s == sub && name.starts_with(begins) && name.ends_with(".txt"))
}

fn read(cooked: &Path) -> Small {
    let mut out = Small { files: HashMap::new(), whole: [false; KEPT.len()] };
    let mut room = MOST;
    for (k, (sub, begins)) in KEPT.iter().enumerate() {
        let dir = if sub.is_empty() { cooked.to_path_buf() } else { cooked.join(sub) };
        // One named file needs no listing of its folder.
        let names: Option<Vec<String>> = if begins.ends_with(".txt") {
            Some(vec![begins.to_string()])
        } else {
            files::list_whole(&dir).ok().map(|l| l.iter().map(|p| files::name(p)).collect())
        };
        let Some(names) = names else { continue };
        let mut whole = true;
        for name in names.into_iter().filter(|n| kind(sub, n) == Some(k)) {
            let text = files::open(dir.join(&name)).and_then(|f| {
                use std::io::Read;
                let mut b = Vec::new();
                f.take(LARGEST.min(room) + 1).read_to_end(&mut b)?;
                Ok(b)
            });
            match text.ok().filter(|b| b.len() as u64 <= LARGEST.min(room)).and_then(|b| String::from_utf8(b).ok()) {
                Some(t) => {
                    room -= t.len() as u64;
                    out.files.insert((k, name.into()), t.into());
                }
                None => whole = false,
            }
        }
        out.whole[k] = whole;
    }
    out
}

fn sizes(s: &Small) -> (usize, usize) {
    (s.files.len(), s.files.values().map(|t| t.len()).sum())
}

fn now() -> std::sync::RwLockReadGuard<'static, Option<Small>> {
    SMALL.read().unwrap_or_else(|p| p.into_inner())
}

/// `s` as one file: magic, the stamp, which folders were whole, then kind, name and text of
/// each, lengths before each; a checksum over all at the end.
fn write(s: &Small, stamp: &str) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let mut put = |b: &[u8]| {
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(b);
    };
    put(stamp.as_bytes());
    put(&s.whole.map(u8::from));
    let mut files: Vec<_> = s.files.iter().collect();
    files.sort_unstable_by_key(|f| f.0);
    for ((k, name), text) in files {
        put(&[*k as u8]);
        put(name.as_bytes());
        put(text.as_bytes());
    }
    out.extend_from_slice(&crate::voice_times::checksum(&out).to_le_bytes());
    out
}

fn parse(b: &[u8], stamp: &str) -> Option<Small> {
    let (body, sum) = b.split_at_checked(b.len().checked_sub(8)?)?;
    if crate::voice_times::checksum(body).to_le_bytes() != sum {
        return None;
    }
    let mut rest = body.strip_prefix(MAGIC)?;
    let mut take = || {
        let (n, after) = rest.split_at_checked(4)?;
        let (item, after) = after.split_at_checked(u32::from_le_bytes(n.try_into().ok()?) as usize)?;
        rest = after;
        Some(item)
    };
    if take()? != stamp.as_bytes() {
        return None;
    }
    let whole: [u8; KEPT.len()] = take()?.try_into().ok()?;
    let mut s = Small { files: HashMap::new(), whole: whole.map(|w| w == 1) };
    while let Some(k) = take() {
        let k = *k.first()? as usize;
        let name = std::str::from_utf8(take()?).ok()?;
        s.files.insert((k, name.into()), std::str::from_utf8(take()?).ok()?.into());
    }
    Some(s)
}

/// Takes them all from the cooked folder's pack (`crate::datapack`), where they are among what a
/// start reads ahead: no file of the last start's is needed, and nothing is read a second time.
/// None without a pack, and with mods as a layer, whose files lie loose.
pub fn from_pack(cooked: &Path) -> Option<(usize, usize)> {
    if files::stamp() != 0 || !matches!(crate::datapack::find(&cooked.join("weapon/list.txt")), crate::datapack::Found::In(..)) {
        return None;
    }
    let s = read(cooked);
    if s.files.is_empty() {
        return None;
    }
    let n = sizes(&s);
    *SMALL.write().unwrap_or_else(|p| p.into_inner()) = Some(s);
    Some(n)
}

/// The last start's files out of `at`, when the same build made it from the same folder
/// (`stamp`): how many and how many bytes.
pub fn recall(at: &Path, stamp: &str) -> Option<(usize, usize)> {
    if std::fs::metadata(at).ok()?.len() > MOST + (256 << 10) {
        return None;
    }
    let s = parse(&std::fs::read(at).ok()?, stamp)?;
    let n = sizes(&s);
    SMALL.write().unwrap_or_else(|p| p.into_inner()).get_or_insert(s);
    Some(n)
}

/// Reads them all from the cooked folder (on a worker, once a run) and, where that differs
/// from what [`recall`] brought, takes them instead and writes `at` anew. How many, how many
/// bytes, and whether they differed.
pub fn keep(cooked: &Path, at: &Path, stamp: &str) -> (usize, usize, bool) {
    let s = read(cooked);
    let (files, bytes) = sizes(&s);
    // A folder that was not read whole (the card refuses now and then) replaces nothing.
    let better = |old: &Small| old.whole.iter().zip(&s.whole).all(|(o, n)| *n || !*o);
    let differs = now().as_ref().is_none_or(|old| *old != s && better(old));
    if differs {
        let out = write(&s, stamp);
        *SMALL.write().unwrap_or_else(|p| p.into_inner()) = Some(s);
        let tmp = at.with_extension("tmp");
        if std::fs::write(&tmp, out).is_ok() {
            // The Vita's rename does not replace a file that stands.
            let _ = std::fs::remove_file(at);
            let _ = std::fs::rename(&tmp, at);
        }
    }
    (files, bytes, differs)
}

/// The text of `<cooked>/<sub>/<name>`: from memory once [`keep`] is through.
pub fn text(cooked: &Path, sub: &str, name: &str) -> Option<Arc<str>> {
    let known = now().as_ref().map(|s| find(s, sub, name));
    match known {
        Some(Known::Text(t)) => Some(t),
        Some(Known::Missing) => None,
        _ => files::read_to_string(cooked.join(sub).join(name)).ok().map(Into::into),
    }
}

enum Known {
    Text(Arc<str>),
    Missing,
    AskCard,
}

fn find(s: &Small, sub: &str, name: &str) -> Known {
    let Some(k) = kind(sub, name) else { return Known::AskCard };
    match s.files.get(&(k, name.into())) {
        Some(t) => Known::Text(t.clone()),
        None if s.whole[k] => Known::Missing,
        None => Known::AskCard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_gives_them_all_and_a_loose_folder_is_left_to_the_last_start() {
        let dir = std::env::temp_dir().join(format!("nvv-small-pack-{}", std::process::id()));
        for (f, t) in [("weapon/list.txt", "1"), ("weapon/00000001.txt", "gun"), ("sky/climate_1.txt", "sun"), ("actors/x.txt", "x")] {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), t).unwrap();
        }
        assert!(from_pack(&dir).is_none());
        let loose = read(&dir);
        crate::datapack::write(&dir, &dir, true).unwrap().unwrap();
        assert!(crate::datapack::mount(&dir));
        assert!(read(&dir) == loose && loose.files.len() == 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn kept_files_are_the_cards_and_a_missing_one_is_known() {
        let dir = std::env::temp_dir().join(format!("nvv-small-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("weapon")).unwrap();
        std::fs::write(dir.join("weapon/0000434C.txt"), "damage 16").unwrap();
        std::fs::write(dir.join("weapon/00000BAD.txt"), vec![b'x'; LARGEST as usize + 1]).unwrap();
        let s = read(&dir);
        assert!(matches!(find(&s, "weapon", "0000434C.txt"), Known::Text(t) if &*t == "damage 16"));
        // One too large is left on the card, and so nothing is said to be missing.
        assert!(matches!(find(&s, "weapon", "00000BAD.txt"), Known::AskCard));
        assert!(matches!(find(&s, "weapon", "00000001.txt"), Known::AskCard));
        std::fs::remove_file(dir.join("weapon/00000BAD.txt")).unwrap();
        let s = read(&dir);
        assert!(matches!(find(&s, "weapon", "00000001.txt"), Known::Missing));
        // One file and back: the same; another build's, a cut or a changed one is not used.
        let one = write(&s, "build 1");
        assert!(parse(&one, "build 1").is_some_and(|b| b == s));
        assert!(parse(&one, "build 2").is_none());
        assert!(parse(&one[..one.len() - 3], "build 1").is_none());
        let mut bad = one.clone();
        bad[20] ^= 1;
        assert!(parse(&bad, "build 1").is_none());
        // A folder that is not there, and files that are not kept, are asked of the card.
        assert!(matches!(find(&s, "sky", "climate_000DA726.txt"), Known::AskCard));
        assert!(matches!(find(&s, "sky", "sky.txt"), Known::AskCard));
        std::fs::remove_file(dir.join("weapon/0000434C.txt")).unwrap();
        std::fs::remove_dir(dir.join("weapon")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
