// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooked folder's big lists (`actors/loose.txt`, `sound/ambient.txt`...) with their words
//! read already. As text they are lines of words with a space between; taking 5.5 MB of that
//! apart and reading its numbers held a worker of the Vita for 5.5 s (2026-12-25). A table has
//! the same lines and words, each word four bytes: a number, a reference, a place, or which text
//! of the table's own.
//!
//! Nothing is lost: [`Table::text`] gives back the text it was made of, byte for byte, and
//! [`make`] makes none of a text where that would not hold. What a word reads as (a number, a
//! hexadecimal one...) is what its text reads as, so that a list is read the same from either
//! ([`Sheet`]).
//!
//! The file, little endian: `NVLT`, then six counts (version, lines, shapes, their words' kinds,
//! words, texts), the bytes of the texts; the shapes' ends in the kinds; the kinds; each line's
//! shape (u16); the words (u32); the texts' ends; the texts.

use crate::interiors::Place;
use std::borrow::Cow;
use std::collections::HashMap;
use std::str::FromStr;

pub const MAGIC: &[u8; 4] = b"NVLT";
const VERSION: u32 = 1;
const HEAD: usize = 4 + 7 * 4;
/// The largest that is read.
const LARGEST: usize = 64 << 20;

/// The lists read as [`Sheet`]s: those worth a table. Every other text stays one.
pub const LISTS: &[&str] = &[
    "actors/activators.txt",
    "actors/actors.txt",
    "actors/containers.txt",
    "actors/faces.txt",
    "actors/furniture.txt",
    "actors/item_looks.txt",
    "actors/loose.txt",
    "actors/objects.txt",
    "actors/poses.txt",
    "actors/sounds.txt",
    "actors/terminals.txt",
    "actors/triggers.txt",
    "actors/walk.txt",
    "interiors/lights.txt",
    "interiors/switched.txt",
    "sound/ambient.txt",
    "world/lights.txt",
    "world/walls.txt",
];

// What a word is.
const TEXT: u8 = 0;
const INT: u8 = 1;
const HEX: u8 = 2;
const WORLD: u8 = 3;
const ROOM: u8 = 4;
/// A number as Rust writes it; with so many digits after the point: `FLOAT` + 1 to 6.
const FLOAT: u8 = 5;
const DIGITS: u8 = 6;

fn hex8(w: &str) -> Option<u32> {
    (w.len() == 8 && w.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))).then(|| u32::from_str_radix(w, 16).ok()).flatten()
}

/// How a word is kept, None as a text.
fn kind_of(w: &str) -> Option<(u8, u32)> {
    if let Some(v) = hex8(w) {
        return Some((HEX, v));
    }
    if let Some(v) = w.strip_prefix('W').and_then(hex8) {
        return Some((WORLD, v));
    }
    if let Some(v) = w.strip_prefix('I').and_then(hex8) {
        return Some((ROOM, v));
    }
    if !w.starts_with(|c: char| c.is_ascii_digit() || c == '-') || w.len() > 48 {
        return None;
    }
    if let Some(v) = w.parse::<i32>().ok().filter(|v| v.to_string() == w) {
        return Some((INT, v as u32));
    }
    let v: f32 = w.parse().ok()?;
    let digits = w.split_once('.').map_or(0, |(_, d)| d.len());
    let as_written = |kind| (written(kind, v.to_bits()) == w).then_some((kind, v.to_bits()));
    if (1..=DIGITS as usize).contains(&digits) {
        if let Some(k) = as_written(FLOAT + digits as u8) {
            return Some(k);
        }
    }
    as_written(FLOAT)
}

/// The text of a word that is not kept as one.
fn written(kind: u8, v: u32) -> String {
    match kind {
        INT => (v as i32).to_string(),
        HEX => format!("{v:08X}"),
        WORLD => format!("W{v:08X}"),
        ROOM => format!("I{v:08X}"),
        FLOAT => f32::from_bits(v).to_string(),
        k => format!("{:.*}", (k - FLOAT) as usize, f32::from_bits(v)),
    }
}

/// The table of a text; None for one that is not lines of words with one space between, or too
/// uneven for a table.
pub fn make(text: &str) -> Option<Vec<u8>> {
    let body = text.strip_suffix('\n')?;
    let (mut shapes, mut shape_ends, mut kinds) = (HashMap::<Vec<u8>, u16>::new(), Vec::<u32>::new(), Vec::<u8>::new());
    let (mut lines, mut words) = (Vec::<u16>::new(), Vec::<u32>::new());
    let (mut texts, mut text_ends, mut bytes) = (HashMap::<&str, u32>::new(), Vec::<u32>::new(), String::new());
    for l in body.split('\n') {
        let mut shape = Vec::new();
        if !l.is_empty() {
            for w in l.split(' ') {
                if w.is_empty() || w.contains(['\r', '\t']) {
                    return None;
                }
                let (kind, v) = kind_of(w).unwrap_or_else(|| {
                    let n = texts.len() as u32;
                    (TEXT, *texts.entry(w).or_insert_with(|| {
                        bytes.push_str(w);
                        text_ends.push(bytes.len() as u32);
                        n
                    }))
                });
                shape.push(kind);
                words.push(v);
            }
        }
        let n = shapes.len();
        let id = match shapes.get(&shape) {
            Some(&id) => id,
            None => {
                let id = u16::try_from(n).ok()?;
                kinds.extend_from_slice(&shape);
                shape_ends.push(kinds.len() as u32);
                shapes.insert(shape, id);
                id
            }
        };
        lines.push(id);
    }
    let mut out = MAGIC.to_vec();
    for n in [VERSION as usize, lines.len(), shape_ends.len(), kinds.len(), words.len(), text_ends.len(), bytes.len()] {
        out.extend(u32::try_from(n).ok()?.to_le_bytes());
    }
    out.extend(shape_ends.iter().flat_map(|v| v.to_le_bytes()));
    out.extend(&kinds);
    out.extend(lines.iter().flat_map(|v| v.to_le_bytes()));
    out.extend(words.iter().flat_map(|v| v.to_le_bytes()));
    out.extend(text_ends.iter().flat_map(|v| v.to_le_bytes()));
    out.extend(bytes.as_bytes());
    // Only what gives the same text again.
    Table::read(out).filter(|t| t.text() == text).map(|t| t.bytes)
}

/// A table read from its file.
#[derive(Debug)]
pub struct Table {
    bytes: Vec<u8>,
    lines: usize,
    shapes: usize,
    texts: usize,
    /// Where the kinds, the lines, the words, the texts' ends and the texts begin.
    kinds: usize,
    shape_of: usize,
    words: usize,
    ends: usize,
    text: usize,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
}

impl Table {
    /// None for a file that is not a whole table.
    pub fn read(bytes: Vec<u8>) -> Option<Table> {
        if bytes.len() < HEAD || bytes.len() > LARGEST || &bytes[..4] != MAGIC || u32_at(&bytes, 4) != VERSION {
            return None;
        }
        let n = |k: usize| Some(u32_at(&bytes, 8 + k * 4) as usize).filter(|n| *n <= LARGEST);
        let (lines, shapes, kinds_n, words_n, texts, text_n) = (n(0)?, n(1)?, n(2)?, n(3)?, n(4)?, n(5)?);
        let kinds = HEAD + shapes * 4;
        let shape_of = kinds + kinds_n;
        let words = shape_of + lines * 2;
        let ends = words + words_n * 4;
        let text = ends + texts * 4;
        if text + text_n != bytes.len() {
            return None;
        }
        let rising = |at: usize, n: usize, end: usize| {
            let mut last = 0;
            (0..n).all(|k| {
                let v = u32_at(&bytes, at + k * 4) as usize;
                std::mem::replace(&mut last, v) <= v
            }) && last == end
        };
        if !rising(HEAD, shapes, kinds_n) || !rising(ends, texts, text_n) || bytes[kinds..shape_of].iter().any(|k| *k > FLOAT + DIGITS) {
            return None;
        }
        std::str::from_utf8(&bytes[text..]).ok()?;
        let t = Table { bytes, lines, shapes, texts, kinds, shape_of, words, ends, text };
        let mut sum = 0;
        for k in 0..lines {
            let s = t.shape(k);
            if s >= shapes {
                return None;
            }
            sum += t.kinds(s).len();
        }
        (sum == words_n).then_some(t)
    }

    fn shape(&self, line: usize) -> usize {
        let at = self.shape_of + line * 2;
        u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]) as usize
    }

    fn kinds(&self, shape: usize) -> &[u8] {
        debug_assert!(shape < self.shapes);
        let a = if shape == 0 { 0 } else { u32_at(&self.bytes, HEAD + shape * 4 - 4) as usize };
        &self.bytes[self.kinds + a..self.kinds + u32_at(&self.bytes, HEAD + shape * 4) as usize]
    }

    fn word(&self, at: usize) -> u32 {
        u32_at(&self.bytes, self.words + at * 4)
    }

    fn string(&self, k: u32) -> &str {
        let k = k as usize;
        if k >= self.texts {
            return "";
        }
        let a = if k == 0 { 0 } else { u32_at(&self.bytes, self.ends + k * 4 - 4) as usize };
        let z = u32_at(&self.bytes, self.ends + k * 4) as usize;
        std::str::from_utf8(&self.bytes[self.text + a..self.text + z]).unwrap_or_default()
    }

    /// The text it was made of.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.bytes.len() * 2);
        for l in (Lines { from: Source::Table(self, 0, 0) }) {
            for k in 0..l.len() {
                if k > 0 {
                    out.push(' ');
                }
                out.push_str(&l.str(k));
            }
            out.push('\n');
        }
        out
    }
}

/// A cooked list, as a table or as text.
#[derive(Debug)]
pub enum Sheet {
    Table(Table),
    Text(String),
}

impl Default for Sheet {
    fn default() -> Sheet {
        Sheet::Text(String::new())
    }
}

impl Sheet {
    pub fn lines(&self) -> Lines<'_> {
        match self {
            Sheet::Table(t) => Lines { from: Source::Table(t, 0, 0) },
            Sheet::Text(t) => lines(t),
        }
    }
}

/// The lines of a text, to be read as a table's.
pub fn lines(text: &str) -> Lines<'_> {
    Lines { from: Source::Text(text.lines()) }
}

/// One line, by itself.
pub fn line(text: &str) -> Line<'_> {
    Line(Words::Text(text.split(' ').filter(|w| !w.is_empty()).collect()))
}

enum Source<'a> {
    /// The next line and its first word.
    Table(&'a Table, usize, usize),
    Text(std::str::Lines<'a>),
}

pub struct Lines<'a> {
    from: Source<'a>,
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.from {
            Source::Table(t, at, _) => (t.lines - at, Some(t.lines - at)),
            Source::Text(l) => l.size_hint(),
        }
    }

    fn next(&mut self) -> Option<Line<'a>> {
        match &mut self.from {
            Source::Text(l) => l.next().map(line),
            Source::Table(t, at, word) => {
                if *at >= t.lines {
                    return None;
                }
                let kinds = t.kinds(t.shape(*at));
                let first = *word;
                *at += 1;
                *word += kinds.len();
                Some(Line(Words::Table(t, kinds, first)))
            }
        }
    }
}

enum Words<'a> {
    Table(&'a Table, &'a [u8], usize),
    Text(Vec<&'a str>),
}

/// A line's words. A word that is not there reads as None, or as an empty text.
pub struct Line<'a>(Words<'a>);

impl<'a> Line<'a> {
    pub fn len(&self) -> usize {
        match &self.0 {
            Words::Table(_, k, _) => k.len(),
            Words::Text(w) => w.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn at(&self, k: usize) -> Option<(u8, u32)> {
        match &self.0 {
            Words::Table(t, kinds, first) => kinds.get(k).map(|kind| (*kind, t.word(first + k))),
            Words::Text(_) => None,
        }
    }

    /// The word as it is written.
    pub fn str(&self, k: usize) -> Cow<'a, str> {
        match &self.0 {
            Words::Text(w) => Cow::Borrowed(w.get(k).copied().unwrap_or_default()),
            Words::Table(t, ..) => {
                let t: &'a Table = t;
                match self.at(k) {
                    None => Cow::Borrowed(""),
                    Some((TEXT, v)) => Cow::Borrowed(t.string(v)),
                    Some((kind, v)) => Cow::Owned(written(kind, v)),
                }
            }
        }
    }

    /// As [`Line::str`], None for `-` and for no word.
    pub fn some(&self, k: usize) -> Option<Cow<'a, str>> {
        Some(self.str(k)).filter(|w| !w.is_empty() && w != "-")
    }

    pub fn is(&self, k: usize, word: &str) -> bool {
        self.str(k) == word
    }

    /// The words from `k` on, with spaces between.
    pub fn rest(&self, k: usize) -> String {
        let mut out = String::new();
        for i in k..self.len() {
            if i > k {
                out.push(' ');
            }
            out.push_str(&self.str(i));
        }
        out
    }

    /// The word as `str::parse::<f32>` reads it.
    pub fn f32(&self, k: usize) -> Option<f32> {
        match self.at(k) {
            Some((INT, v)) => Some(v as i32 as f32),
            Some((kind, v)) if kind >= FLOAT => Some(f32::from_bits(v)),
            _ => self.str(k).parse().ok(),
        }
    }

    /// The word as `u32::from_str_radix(_, 16)` reads it.
    pub fn hex(&self, k: usize) -> Option<u32> {
        match self.at(k) {
            Some((HEX, v)) => Some(v),
            _ => u32::from_str_radix(&self.str(k), 16).ok(),
        }
    }

    /// The word as `str::parse` reads it into a whole number.
    pub fn int<T: FromStr + TryFrom<i32>>(&self, k: usize) -> Option<T> {
        match self.at(k) {
            Some((INT, v)) => T::try_from(v as i32).ok(),
            _ => self.str(k).parse().ok(),
        }
    }

    /// `W000DA726` or `I00104C1D`.
    pub fn place(&self, k: usize) -> Option<Place> {
        match self.at(k) {
            Some((WORLD, v)) => Some(Place::Exterior(v)),
            Some((ROOM, v)) => Some(Place::Interior(v)),
            _ => {
                let w = self.str(k);
                let id = |rest: &str| u32::from_str_radix(rest, 16).ok();
                match w.split_at_checked(1)? {
                    ("W", r) => id(r).map(Place::Exterior),
                    ("I", r) => id(r).map(Place::Interior),
                    _ => None,
                }
            }
        }
    }
}

/// What the same text in many lines stands for, made once: a table knows its texts by number, so
/// that a word seen before costs no look at its letters.
pub struct Same<T> {
    by_number: Vec<Option<T>>,
    by_text: HashMap<String, T>,
}

impl<T> Default for Same<T> {
    fn default() -> Same<T> {
        Same { by_number: Vec::new(), by_text: HashMap::new() }
    }
}

impl<T: Clone> Same<T> {
    /// What word `k` of `l` stands for. All lines are of one list.
    pub fn of(&mut self, l: &Line, k: usize, make: impl FnOnce(&str) -> T) -> T {
        if let (Words::Table(t, ..), Some((TEXT, n))) = (&l.0, l.at(k)) {
            if self.by_number.is_empty() {
                self.by_number.resize(t.texts, None);
            }
            if let Some(slot) = self.by_number.get_mut(n as usize) {
                return slot.get_or_insert_with(|| make(t.string(n))).clone();
            }
        }
        let word = l.str(k);
        if let Some(had) = self.by_text.get(&*word) {
            return had.clone();
        }
        let new = make(&word);
        self.by_text.insert(word.into_owned(), new.clone());
        new
    }
}

/// Whether every word of every line reads alike in the table and in the text: the converter's
/// check of its own work.
pub fn alike(table: &Table, text: &str) -> bool {
    let (mut a, mut b) = (Lines { from: Source::Table(table, 0, 0) }, lines(text));
    let same = |x: Option<f32>, y: Option<f32>| x.map(f32::to_bits) == y.map(f32::to_bits);
    loop {
        let (x, y) = match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.len() == y.len() => (x, y),
            _ => return false,
        };
        for k in 0..x.len() {
            let alike = x.str(k) == y.str(k)
                && same(x.f32(k), y.f32(k))
                && x.hex(k) == y.hex(k)
                && x.int::<i32>(k) == y.int::<i32>(k)
                && x.int::<u32>(k) == y.int::<u32>(k)
                && x.int::<u8>(k) == y.int::<u8>(k)
                && x.place(k) == y.place(k);
            if !alike {
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXTS: &str = "0007F69E I0007EA61 -575 -4060 8258 4.712 12 s Стул\n\nW00000012 12 00000012 0000001F -0 -0.00 0.5 .5 5. 1e3 1.50 3000000000 16777217 NaN inf - +4 007 abcdef12 0.00000001 -2147483648\nI0007EA6 I0007ea61 1.123456789 -0.00012207031 7.322754 9999999999999999999999\n";

    #[test]
    fn a_table_gives_its_text_again_and_every_word_reads_as_the_text_does() {
        let t = Table::read(make(TEXTS).unwrap()).unwrap();
        assert_eq!(t.text(), TEXTS);
        assert!(alike(&t, TEXTS));
        let l = t.kinds(t.shape(0)).to_vec();
        assert_eq!(l, [HEX, ROOM, INT, INT, INT, FLOAT + 3, INT, TEXT, TEXT]);
        let s = Sheet::Table(t);
        let l = s.lines().next().unwrap();
        assert_eq!((l.hex(0), l.place(1), l.f32(5), l.int::<u8>(6), l.rest(7)), (Some(0x7F69E), Some(Place::Interior(0x7EA61)), Some(4.712), Some(12), "s Стул".to_string()));
        assert_eq!((l.f32(20), l.str(20).as_ref(), l.some(20)), (None, "", None));
    }

    #[test]
    fn no_table_of_a_text_it_would_not_give_again() {
        for t in ["", "a", "a  b\n", " a\n", "a \n", "a\tb\n", "a\r\n"] {
            assert!(make(t).is_none(), "{t:?}");
        }
        assert!(make("\n").is_some() && make("a\n\n").is_some());
    }

    #[test]
    fn half_a_table_is_none_and_a_damaged_one_does_not_end_the_game() {
        let whole = make(TEXTS).unwrap();
        for n in 0..whole.len() {
            assert!(Table::read(whole[..n].to_vec()).is_none());
        }
        for at in 0..whole.len() {
            for v in [0, 1, 0x7F, 0xFF] {
                let mut b = whole.clone();
                b[at] = v;
                if let Some(t) = Table::read(b) {
                    let _ = (t.text(), alike(&t, TEXTS));
                }
            }
        }
    }
}
