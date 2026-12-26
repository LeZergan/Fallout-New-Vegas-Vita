//! How cooked files are packed: `NVZ2`, made to be read fast on the Vita.
//!
//! The Vita inflates zlib (`NVZ1`, still read) at about the speed its card reads, so a file
//! was paid for twice. LZ4 unpacks many times faster but packs worse; sorting the bytes first
//! makes up for it. Vertices are stored one byte column after the other, each byte as the
//! difference from the vertex before: what neighbours have in common becomes runs of zeros.
//!
//! Format (little endian): `NVZ2`, the unpacked length (u32), the filter (u8), three zero
//! bytes, the payload's length (u32), then the payload as one LZ4 block. Filters: 0, the bytes
//! as they are; 1 to 253, columns of that stride (`columns`); 254, runs with a stride each
//! (`pack_runs`).

use std::io;

pub const MAGIC: &[u8; 4] = b"NVZ2";
pub const HEADER: usize = 16;
pub const FILTER_RUNS: u8 = 254;
/// The stride of a run of u16 indices ([`index_columns`]).
pub const INDICES: u32 = u32::MAX;
/// The largest file unpacked: far over any cooked file, far under what a broken length asks.
const MAX_BYTES: usize = 64 << 20;
/// The strides tried for a file of no known layout: shorts, floats, float triples.
const STRIDES: [u8; 4] = [0, 2, 4, 12];

fn bad(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("packed file: {m}"))
}

/// `payload` packed, standing for `len` bytes once its filter is undone.
pub fn seal(len: usize, filter: u8, payload: &[u8]) -> Vec<u8> {
    if LIKE.with_borrow_mut(|l| l.as_mut().is_some_and(|l| l.is(len, filter, payload))) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(payload.len() / 3 + HEADER);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&[filter, 0, 0, 0]);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    compress(payload, &mut out);
    out
}

/// A packed file undone, while the one to take its place is made ([`unless_same`]).
struct Like {
    was: (u8, usize, Vec<u8>),
    same: bool,
}

impl Like {
    fn is(&mut self, len: usize, filter: u8, payload: &[u8]) -> bool {
        self.same = self.was.0 == filter && self.was.1 == len && self.was.2 == payload;
        self.same
    }
}

thread_local! {
    static LIKE: std::cell::RefCell<Option<Like>> = const { std::cell::RefCell::new(None) };
}

/// The one packed file `make` makes, or None when `was` holds the same: undoing a file is a
/// hundred times quicker than packing one, and a cook of mods makes much that comes out as the
/// game's own.
pub fn unless_same(was: &[u8], make: impl FnOnce() -> Vec<u8>) -> Option<Vec<u8>> {
    LIKE.set(open(was).ok().flatten().map(|was| Like { was, same: false }));
    let made = make();
    let same = LIKE.take().is_some_and(|l| l.same);
    (!same && made != was).then_some(made)
}

/// The filter, the unpacked length and the payload of a packed file; None for another file.
pub fn open(bytes: &[u8]) -> io::Result<Option<(u8, usize, Vec<u8>)>> {
    if bytes.len() < HEADER || &bytes[..4] != MAGIC {
        return Ok(None);
    }
    let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
    let (len, payload_len) = (u32_at(4), u32_at(12));
    if len > MAX_BYTES || payload_len > MAX_BYTES {
        return Err(bad("too long"));
    }
    let mut payload = vec![0u8; payload_len];
    match lz4_flex::block::decompress_into(&bytes[HEADER..], &mut payload) {
        Ok(n) if n == payload_len => Ok(Some((bytes[8], len, payload))),
        Ok(_) => Err(bad("wrong unpacked length")),
        Err(e) => Err(bad(&e.to_string())),
    }
}

/// Packs bytes of no known layout with the filter that suits them best.
pub fn pack(bytes: &[u8]) -> Vec<u8> {
    let (filter, payload) = STRIDES
        .iter()
        .map(|&s| {
            let mut payload = Vec::with_capacity(bytes.len());
            columns(bytes, s as usize, &mut payload);
            (s, payload)
        })
        // A quick compressor tells which is best; the slow one then packs that.
        .min_by_key(|(_, p)| lz4_flex::block::compress(p).len())
        .unwrap();
    seal(bytes.len(), filter, &payload)
}

/// Packs bytes of a known layout: `runs` of (length, stride; 0 as they are, [`INDICES`]),
/// one after the other, the rest as it is.
pub fn pack_runs(bytes: &[u8], runs: &[(usize, u32)]) -> Vec<u8> {
    let mut payload = (runs.len() as u32).to_le_bytes().to_vec();
    for (len, stride) in runs {
        payload.extend_from_slice(&(*len as u32).to_le_bytes());
        payload.extend_from_slice(&stride.to_le_bytes());
    }
    let mut rest = bytes;
    for &(len, stride) in runs {
        let (run, after) = rest.split_at(len);
        rest = after;
        if stride == INDICES {
            let indices: Vec<u16> = run.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            index_columns(&indices, &mut payload);
        } else {
            columns(run, stride as usize, &mut payload);
        }
    }
    payload.extend_from_slice(rest);
    seal(bytes.len(), FILTER_RUNS, &payload)
}

/// How far back an LZ4 match reaches.
const HISTORY: usize = 65_535;

/// An LZ4 block undone piece by piece [documented: lz4_Block_format.md]: only the last
/// [`HISTORY`] bytes and the piece asked for are in memory, never the whole.
struct Unlz4<'a> {
    src: &'a [u8],
    /// What the sequence under way still has to give: literals, then a match that far back.
    literals: usize,
    matched: usize,
    back: usize,
    /// The token's low half, between a sequence's literals and its match.
    match_next: Option<u8>,
    /// The bytes before, then the piece; `used` of them are set.
    buf: Vec<u8>,
    used: usize,
}

impl<'a> Unlz4<'a> {
    fn new(src: &'a [u8]) -> Self {
        Unlz4 { src, literals: 0, matched: 0, back: 0, match_next: None, buf: Vec::new(), used: 0 }
    }

    fn byte(&mut self) -> io::Result<u8> {
        let (b, rest) = self.src.split_first().ok_or_else(|| bad("cut short"))?;
        self.src = rest;
        Ok(*b)
    }

    /// A length of the token's four bits, longer by the bytes that follow.
    fn length(&mut self, bits: u8) -> io::Result<usize> {
        let mut n = bits as usize;
        if bits == 15 {
            loop {
                let b = self.byte()?;
                n += b as usize;
                if n > MAX_BYTES {
                    return Err(bad("too long"));
                }
                if b != 255 {
                    break;
                }
            }
        }
        Ok(n)
    }

    /// The next `n` bytes.
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        let keep = self.used.min(HISTORY);
        self.buf.copy_within(self.used - keep..self.used, 0);
        let end = keep + n;
        if self.buf.len() < end {
            self.buf.resize(end, 0);
        }
        let mut at = keep;
        while at < end {
            // A whole sequence of the usual kind (under 15 literals, a match of up to 18) where
            // there is room to copy in sixteens: nearly all are.
            while !(end - at < 48 || self.src.len() < 32) && self.literals == 0 && self.matched == 0 && self.match_next.is_none() {
                let src: &[u8; 32] = self.src[..32].try_into().unwrap();
                let (lit, len) = ((src[0] >> 4) as usize, (src[0] & 15) as usize);
                if lit == 15 || len == 15 {
                    break;
                }
                let back = u16::from_le_bytes([src[1 + lit], src[2 + lit]]) as usize;
                let m = at + lit;
                if back < 16 || back > m {
                    break;
                }
                let piece: [u8; 16] = src[1..17].try_into().unwrap();
                self.buf[at..at + 16].copy_from_slice(&piece);
                let to = &mut self.buf[m - back..m + 32];
                let piece: [u8; 16] = to[..16].try_into().unwrap();
                to[back..back + 16].copy_from_slice(&piece);
                let piece: [u8; 2] = to[16..18].try_into().unwrap();
                to[back + 16..back + 18].copy_from_slice(&piece);
                self.src = &self.src[3 + lit..];
                at = m + len + 4;
            }
            if self.literals > 0 {
                let k = self.literals.min(end - at);
                let (now, rest) = self.src.split_at_checked(k).ok_or_else(|| bad("cut short"))?;
                self.buf[at..at + k].copy_from_slice(now);
                self.src = rest;
                self.literals -= k;
                at += k;
            } else if self.matched > 0 {
                let k = self.matched.min(end - at);
                let from = at.checked_sub(self.back).ok_or_else(|| bad("a match before the start"))?;
                // One that overlaps itself repeats: what is copied doubles each time.
                let mut done = 0;
                while done < k {
                    let c = (self.back + done).min(k - done);
                    self.buf.copy_within(from..from + c, at + done);
                    done += c;
                }
                self.matched -= k;
                at += k;
            } else if let Some(bits) = self.match_next.take() {
                self.back = u16::from_le_bytes([self.byte()?, self.byte()?]) as usize;
                if self.back == 0 {
                    return Err(bad("a match of nothing"));
                }
                self.matched = self.length(bits)? + 4;
            } else {
                let token = self.byte()?;
                self.literals = self.length(token >> 4)?;
                self.match_next = Some(token & 15);
            }
        }
        self.used = end;
        Ok(&self.buf[keep..end])
    }
}

/// A file packed by its runs ([`pack_runs`]), undone a run at a time: what reads it piece by
/// piece needs no block as long as the whole of it. A heap used for hours has none of 30 MiB,
/// which the biggest rooms are (2026-12-14).
pub struct Runs<'a> {
    from: Unlz4<'a>,
    /// (length, stride) of those still to come, the next one last.
    table: Vec<(usize, u32)>,
}

impl<'a> Runs<'a> {
    /// None for a file that is not one packed by runs.
    pub fn open(bytes: &'a [u8]) -> io::Result<Option<Runs<'a>>> {
        if bytes.len() < HEADER || &bytes[..4] != MAGIC || bytes[8] != FILTER_RUNS {
            return Ok(None);
        }
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let (len, payload_len) = (u32_at(4), u32_at(12));
        if len > MAX_BYTES || payload_len > MAX_BYTES {
            return Err(bad("too long"));
        }
        let mut from = Unlz4::new(&bytes[HEADER..]);
        let count = u32::from_le_bytes(from.take(4)?.try_into().unwrap()) as usize;
        if count.checked_mul(8).and_then(|b| b.checked_add(4 + len)) != Some(payload_len) {
            return Err(bad("wrong length"));
        }
        let word = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
        let table: Vec<(usize, u32)> = from.take(count * 8)?.chunks_exact(8).rev().map(|c| (word(&c[..4]) as usize, word(&c[4..]))).collect();
        if table.iter().try_fold(0usize, |n, r| n.checked_add(r.0)).is_none_or(|n| n > len) {
            return Err(bad("cut short"));
        }
        Ok(Some(Runs { from, table }))
    }

    /// How many runs are still to come.
    pub fn left(&self) -> usize {
        self.table.len()
    }

    /// The next run, undone, at the end of `out`.
    pub fn read(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        let (run, stride) = self.table.pop().ok_or_else(|| bad("cut short"))?;
        let planes = self.from.take(run)?;
        match stride {
            0 => out.extend_from_slice(planes),
            INDICES if run % 2 == 0 => out.extend(index_rows(planes).iter().flat_map(|i| i.to_le_bytes())),
            INDICES => return Err(bad("odd indices")),
            s => {
                let at = out.len();
                out.resize(at + run, 0);
                rows(planes, s as usize, &mut out[at..]);
            }
        }
        Ok(())
    }

    /// As [`Self::read`], a run of indices as such.
    pub fn read_indices(&mut self) -> io::Result<Vec<u16>> {
        match self.table.pop() {
            Some((run, INDICES)) if run % 2 == 0 => Ok(index_rows(self.from.take(run)?)),
            _ => Err(bad("not indices")),
        }
    }
}

/// [`Runs`] between two of its runs, without the file's bytes: a big room is unpacked a run at
/// a time, by one worker after another.
pub struct Paused {
    /// How much of the file is still to be read.
    rest: usize,
    from: Unlz4<'static>,
    table: Vec<(usize, u32)>,
}

impl Paused {
    pub fn new(runs: Runs<'_>) -> Paused {
        let f = runs.from;
        Paused {
            rest: f.src.len(),
            from: Unlz4 { src: &[], literals: f.literals, matched: f.matched, back: f.back, match_next: f.match_next, buf: f.buf, used: f.used },
            table: runs.table,
        }
    }

    /// On with the same file's `bytes`.
    pub fn resume(self, bytes: &[u8]) -> io::Result<Runs<'_>> {
        let at = bytes.len().checked_sub(self.rest).ok_or_else(|| bad("another file"))?;
        let f = self.from;
        let from = Unlz4 { src: &bytes[at..], literals: f.literals, matched: f.matched, back: f.back, match_next: f.match_next, buf: f.buf, used: f.used };
        Ok(Runs { from, table: self.table })
    }
}

fn unpack_runs(len: usize, payload: &[u8]) -> io::Result<Vec<u8>> {
    let short = || bad("cut short");
    let u32_at = |i: usize| Some(u32::from_le_bytes(payload.get(i..i + 4)?.try_into().ok()?));
    let n = u32_at(0).ok_or_else(short)? as usize;
    let mut rest = n.checked_mul(8).and_then(|b| payload.get(4 + b..)).ok_or_else(short)?;
    if rest.len() != len {
        return Err(bad("wrong length"));
    }
    let mut out = vec![0u8; len];
    let mut to = &mut out[..];
    for r in 0..n {
        let (run, stride) = (u32_at(4 + r * 8).ok_or_else(short)? as usize, u32_at(8 + r * 8).ok_or_else(short)?);
        let (planes, after) = rest.split_at_checked(run).ok_or_else(short)?;
        let (into, left) = std::mem::take(&mut to).split_at_mut(run);
        (rest, to) = (after, left);
        match stride {
            0 => into.copy_from_slice(planes),
            INDICES if run % 2 == 0 => into.chunks_exact_mut(2).zip(index_rows(planes)).for_each(|(o, i)| o.copy_from_slice(&i.to_le_bytes())),
            INDICES => return Err(bad("odd indices")),
            s => rows(planes, s as usize, into),
        }
    }
    to.copy_from_slice(rest);
    Ok(out)
}

/// Undoes a stride filter.
pub fn unfilter(filter: u8, len: usize, payload: Vec<u8>) -> io::Result<Vec<u8>> {
    if filter == FILTER_RUNS {
        return unpack_runs(len, &payload);
    }
    if payload.len() != len {
        return Err(bad("wrong length"));
    }
    if filter == u8::MAX {
        return Err(bad("of an earlier cook"));
    }
    if filter == 0 {
        return Ok(payload);
    }
    let mut out = vec![0u8; len];
    rows(&payload, filter as usize, &mut out);
    Ok(out)
}

/// Appends `bytes` (records of `stride` bytes) column by column, each byte less the one above
/// it; what is over after the last whole record follows as it is.
pub fn columns(bytes: &[u8], stride: usize, out: &mut Vec<u8>) {
    if stride == 0 {
        out.extend_from_slice(bytes);
        return;
    }
    let whole = bytes.len() / stride * stride;
    for c in 0..stride {
        let mut above = 0u8;
        for &b in bytes[..whole].iter().skip(c).step_by(stride) {
            out.push(b.wrapping_sub(above));
            above = b;
        }
    }
    out.extend_from_slice(&bytes[whole..]);
}

/// Undoes [`columns`] into `out`, as long as `planes`.
pub fn rows(planes: &[u8], stride: usize, out: &mut [u8]) {
    let n = planes.len() / stride;
    if n > 0 {
        for (c, plane) in planes[..n * stride].chunks_exact(n).enumerate() {
            let mut above = 0u8;
            for (row, d) in out.chunks_exact_mut(stride).zip(plane) {
                above = above.wrapping_add(*d);
                row[c] = above;
            }
        }
    }
    out[n * stride..].copy_from_slice(&planes[n * stride..]);
}

/// Appends indices as the low, then the high bytes of their zigzag differences.
pub fn index_columns(indices: &[u16], out: &mut Vec<u8>) {
    let mut before = 0u16;
    let diffs: Vec<u16> = indices
        .iter()
        .map(|&i| {
            let d = i.wrapping_sub(before) as i16;
            before = i;
            ((d << 1) ^ (d >> 15)) as u16
        })
        .collect();
    out.extend(diffs.iter().map(|d| *d as u8));
    out.extend(diffs.iter().map(|d| (*d >> 8) as u8));
}

/// Undoes [`index_columns`].
pub fn index_rows(planes: &[u8]) -> Vec<u16> {
    let (low, high) = planes.split_at(planes.len() / 2);
    let mut before = 0u16;
    low.iter()
        .zip(high)
        .map(|(l, h)| {
            let z = u16::from_le_bytes([*l, *h]);
            before = before.wrapping_add((z >> 1) ^ (z & 1).wrapping_neg());
            before
        })
        .collect()
}

const MIN_MATCH: usize = 4;
/// An LZ4 block ends with at least these many literals, and its last match starts at least
/// `LAST_START` bytes before the end.
const LAST_LITERALS: usize = 5;
const LAST_START: usize = 12;
const WINDOW: usize = 65535;
/// Places looked at for each match, and a match long enough to stop looking.
const DEPTH: usize = 128;
const LONG: usize = 256;

/// How many bytes from `a` and from `b` (later) are the same, `b` up to `end`.
fn same(src: &[u8], a: usize, b: usize, end: usize) -> usize {
    let (x, y) = (&src[a..a + (end - b)], &src[b..end]);
    let mut n = 0;
    for (p, q) in x.chunks_exact(8).zip(y.chunks_exact(8)) {
        let d = u64::from_le_bytes(p.try_into().unwrap()) ^ u64::from_le_bytes(q.try_into().unwrap());
        if d != 0 {
            return n + d.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    n + x[n..].iter().zip(&y[n..]).take_while(|(p, q)| p == q).count()
}

/// The first of the least in `costs`, and where.
fn least(costs: &[u32]) -> (u32, usize) {
    let min = costs.iter().fold(u32::MAX, |m, &c| m.min(c));
    (min, costs.iter().position(|&c| c == min).unwrap_or(0))
}

/// Appends `src` as one LZ4 block. Small (it runs on the PC, once): the longest match at
/// every place, then the cheapest way through them, from the end backwards.
///
/// It is much of a cook's work, so it looks at memory little: the places with the same four
/// bytes are linked by distance in a ring no longer than the window, four bytes are compared
/// before a match is measured, and eight at a time then. What comes out is what the plain
/// search (the tests' `compress_plainly`) finds, byte for byte.
pub fn compress(src: &[u8], out: &mut Vec<u8>) {
    let n = src.len();
    // The longest match starting at each place: (length, distance).
    let mut best: Vec<(u32, u16)> = vec![(0, 0); n];
    if n > LAST_START {
        let four = |i: usize| u32::from_le_bytes(src[i..i + 4].try_into().unwrap());
        let mut head = vec![u32::MAX; 1 << 16];
        // How far back the place before it with its hash is, by the place's low bits; 0 for
        // none in the window.
        let mut back = vec![0u16; 1 << 16];
        let end = n - LAST_LITERALS;
        let mut skip = 0;
        for i in 0..=n - LAST_START {
            let here = four(i);
            let h = (here.wrapping_mul(2654435761) >> 16) as usize;
            let step = match head[h] {
                u32::MAX => 0,
                at => u16::try_from(i - at as usize).unwrap_or(0),
            };
            if skip > 0 {
                // Inside a long match: the rest of it is a match too.
                skip -= 1;
                let (l, d) = best[i - 1];
                best[i] = (l - 1, d);
            } else {
                // The match before this place, less its first byte, is one here, found again if it
                // is not too many places back: a shorter one is not worth measuring. Only when it
                // was not found again (`sure` too long) is the search made once more for any.
                let sure = if i > 0 { (best[i - 1].0 as usize).saturating_sub(1) } else { 0 };
                let (mut len, mut dist) = (0usize, 0usize);
                for least in [sure, MIN_MATCH] {
                    // `tail`: the last four bytes a match worth it has to have.
                    let need = least.max(MIN_MATCH);
                    let (mut a, mut step, mut need, mut off) = (i, step as usize, need, need - 4);
                    let mut tail = four(i + off);
                    for _ in 0..DEPTH {
                        if step == 0 || i - a + step > WINDOW {
                            break;
                        }
                        a -= step;
                        if four(a + off) == tail {
                            let l = same(src, a, i, end);
                            if l >= need {
                                (len, dist) = (l, i - a);
                                if l >= LONG || i + l >= end {
                                    break;
                                }
                                need = l + 1;
                                off = need - 4;
                                tail = four(i + off);
                            }
                        }
                        step = back[a & 0xFFFF] as usize;
                    }
                    if len > 0 || least <= MIN_MATCH {
                        break;
                    }
                }
                if len >= MIN_MATCH {
                    best[i] = (len as u32, dist as u16);
                    if len >= LONG {
                        skip = len - LONG;
                    }
                }
            }
            back[i & 0xFFFF] = step;
            head[h] = i as u32;
        }
    }
    // The bytes from each place to the end, and the match taken there (0: a literal).
    // A match costs 3 bytes, one more from 19 on, and another each 255.
    let mut cost = vec![0u32; n + 1];
    let mut take = vec![0u32; n];
    for i in (0..n).rev() {
        let (mut c, mut t) = (cost[i + 1] + 1, 0);
        let max = best[i].0 as usize;
        if max >= MIN_MATCH {
            let mut try_from = |from: usize, to: usize, more: u32| {
                if from <= to {
                    let (m, k) = least(&cost[i + from..=i + to]);
                    if m + more < c {
                        (c, t) = (m + more, (from + k) as u32);
                    }
                }
            };
            try_from(MIN_MATCH, max.min(18), 3);
            try_from(19, max.min(80), 4);
            if max > 80 {
                try_from(max, max, 4 + (max as u32 - 19) / 255);
            }
        }
        (cost[i], take[i]) = (c, t);
    }
    let run = |out: &mut Vec<u8>, mut l: usize| {
        while l >= 255 {
            out.push(255);
            l -= 255;
        }
        out.push(l as u8);
    };
    let (mut i, mut from) = (0, 0);
    loop {
        while i < n && take[i] == 0 {
            i += 1;
        }
        let lits = i - from;
        let len = if i < n { take[i] as usize } else { 0 };
        out.push((lits.min(15) << 4) as u8 | len.saturating_sub(MIN_MATCH).min(15) as u8);
        if lits >= 15 {
            run(out, lits - 15);
        }
        out.extend_from_slice(&src[from..i]);
        if len == 0 {
            return;
        }
        out.extend_from_slice(&best[i].1.to_le_bytes());
        if len >= MIN_MATCH + 15 {
            run(out, len - MIN_MATCH - 15);
        }
        i += len;
        from = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`compress`] as it was first written (what the cooked files are packed with): the answer key.
    fn compress_plainly(src: &[u8], out: &mut Vec<u8>) {
        let n = src.len();
        // The longest match starting at each place: (length, distance).
        let mut best: Vec<(u32, u16)> = vec![(0, 0); n];
        if n > LAST_START {
            let hash = |i: usize| (u32::from_le_bytes(src[i..i + 4].try_into().unwrap()).wrapping_mul(2654435761) >> 16) as usize;
            let mut head = vec![u32::MAX; 1 << 16];
            let mut prev = vec![u32::MAX; n];
            let end = n - LAST_LITERALS;
            let mut skip = 0;
            for i in 0..=n - LAST_START {
                let h = hash(i);
                if skip > 0 {
                    // Inside a long match: the rest of it is a match too.
                    skip -= 1;
                    let (l, d) = best[i - 1];
                    best[i] = (l - 1, d);
                } else {
                    let (mut at, mut len, mut dist) = (head[h], 0usize, 0usize);
                    for _ in 0..DEPTH {
                        if at == u32::MAX || i - at as usize > WINDOW {
                            break;
                        }
                        let a = at as usize;
                        if i + len < end && src[a + len] == src[i + len] {
                            let l = src[a..].iter().zip(&src[i..end]).take_while(|(x, y)| x == y).count();
                            if l > len {
                                (len, dist) = (l, i - a);
                                if l >= LONG {
                                    break;
                                }
                            }
                        }
                        at = prev[a];
                    }
                    if len >= MIN_MATCH {
                        best[i] = (len as u32, dist as u16);
                        if len >= LONG {
                            skip = len - LONG;
                        }
                    }
                }
                prev[i] = head[h];
                head[h] = i as u32;
            }
        }
        // The bytes from each place to the end, and the match taken there (0: a literal).
        let match_cost = |l: usize| 3 + if l >= 19 { (l - 19) / 255 + 1 } else { 0 };
        let mut cost = vec![0u32; n + 1];
        let mut take = vec![0u32; n];
        for i in (0..n).rev() {
            cost[i] = cost[i + 1] + 1;
            let max = best[i].0 as usize;
            if max >= MIN_MATCH {
                for l in (MIN_MATCH..=max.min(80)).chain((max > 80).then_some(max)) {
                    let c = cost[i + l] + match_cost(l) as u32;
                    if c < cost[i] {
                        (cost[i], take[i]) = (c, l as u32);
                    }
                }
            }
        }
        let run = |out: &mut Vec<u8>, mut l: usize| {
            while l >= 255 {
                out.push(255);
                l -= 255;
            }
            out.push(l as u8);
        };
        let (mut i, mut from) = (0, 0);
        loop {
            while i < n && take[i] == 0 {
                i += 1;
            }
            let lits = i - from;
            let len = if i < n { take[i] as usize } else { 0 };
            out.push((lits.min(15) << 4) as u8 | len.saturating_sub(MIN_MATCH).min(15) as u8);
            if lits >= 15 {
                run(out, lits - 15);
            }
            out.extend_from_slice(&src[from..i]);
            if len == 0 {
                return;
            }
            out.extend_from_slice(&best[i].1.to_le_bytes());
            if len >= MIN_MATCH + 15 {
                run(out, len - MIN_MATCH - 15);
            }
            i += len;
            from = i;
        }
    }

    #[test]
    fn only_what_differs_is_packed() {
        let (a, b) = (pack_runs(&[7; 300], &[(200, 4)]), pack_runs(&[8; 300], &[(200, 4)]));
        assert_eq!(unless_same(&a, || pack_runs(&[7; 300], &[(200, 4)])), None);
        assert_eq!(unless_same(&a, || pack_runs(&[8; 300], &[(200, 4)])), Some(b));
        assert_eq!(unless_same(b"no", || pack_runs(&[7; 300], &[(200, 4)])), Some(a.clone()));
        assert_eq!(pack_runs(&[7; 300], &[(200, 4)]), a);
    }

    #[test]
    fn the_fast_search_packs_as_the_plain_one() {
        let mut seed = 7u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 16
        };
        let mut kinds: Vec<Vec<u8>> = vec![Vec::new(), vec![5; 11], vec![5; 12], vec![5; 13], vec![0; 70_000], (0..=255).collect()];
        for (letters, len) in [(2, 5_000), (3, 90_000), (17, 90_000), (256, 40_000)] {
            kinds.push((0..len).map(|_| (next() % letters) as u8).collect());
        }
        // Pieces seen before, some just inside and just past the window, with a few bytes changed.
        for reach in [300, 65_000, 65_600] {
            let mut v: Vec<u8> = (0..reach).map(|_| (next() % 9) as u8).collect();
            while v.len() < 200_000 {
                let (back, len) = (reach - (next() as usize % 200), 3 + next() as usize % 700);
                for _ in 0..len {
                    v.push(v[v.len() - back]);
                }
                v.push(next() as u8);
            }
            kinds.push(v);
        }
        for v in &kinds {
            for cut in [0, 1, 7] {
                let v = &v[..v.len().saturating_sub(cut)];
                let (mut a, mut b) = (Vec::new(), Vec::new());
                compress(v, &mut a);
                compress_plainly(v, &mut b);
                assert!(a == b, "{} bytes", v.len());
                assert_eq!(lz4_flex::block::decompress(&a, v.len()).unwrap(), v);
            }
        }
    }

    fn samples() -> Vec<Vec<u8>> {
        let mut seed = 1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };
        let mut all: Vec<Vec<u8>> = (0..40).map(|n| vec![7u8; n]).collect();
        all.extend((0..40).map(|n| (0..n).map(|_| next()).collect::<Vec<u8>>()));
        all.push((0..70_000).map(|_| next()).collect());
        all.push((0..70_000).map(|_| next() & 3).collect());
        all.push(vec![0; 300_000]);
        // Like floats: slow high bytes, noisy low ones.
        all.push((0..20_000u32).flat_map(|i| (i as f32 * 0.37).sin().to_le_bytes()).collect());
        all
    }

    #[test]
    fn everything_comes_back() {
        for s in samples() {
            let p = pack(&s);
            let (f, len, payload) = open(&p).unwrap().unwrap();
            assert_eq!(unfilter(f, len, payload).unwrap(), s, "{} bytes", s.len());
            for stride in [1, 3, 24] {
                let mut c = Vec::new();
                columns(&s, stride, &mut c);
                let mut back = vec![0; s.len()];
                rows(&c, stride, &mut back);
                assert_eq!(back, s);
            }
        }
    }

    #[test]
    fn runs_come_back() {
        for s in samples() {
            let n = s.len();
            let runs = [(n / 7, 0), (n / 5 * 2 / 2 * 2, INDICES), (n / 3, 12), (0, 36), (n / 9, 5000)];
            let p = pack_runs(&s, &runs);
            let (f, len, payload) = open(&p).unwrap().unwrap();
            assert_eq!(unfilter(f, len, payload.clone()).unwrap(), s, "{n} bytes");
            assert!(unfilter(f, len + 1, payload.clone()).is_err());
            for i in 0..payload.len().min(44) {
                let mut d = payload.clone();
                d[i] ^= 0xA5;
                let _ = unfilter(f, len, d);
            }
        }
    }

    #[test]
    fn indices_come_back() {
        let i = [0u16, 1, 2, 2, 1, 65535, 0, 32768, 5, 40000];
        let mut c = Vec::new();
        index_columns(&i, &mut c);
        assert_eq!(index_rows(&c), i);
        assert!(index_rows(&[]).is_empty());
    }

    #[test]
    fn a_damaged_file_is_an_error_not_a_crash() {
        let p = pack(&samples().pop().unwrap());
        assert!(open(&p[..p.len() / 2]).is_err());
        let mut huge = p.clone();
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(open(&huge).is_err());
        for i in (HEADER..p.len()).step_by(97) {
            let mut d = p.clone();
            d[i] ^= 0x5A;
            if let Ok(Some((f, len, payload))) = open(&d) {
                let _ = unfilter(f, len, payload);
            }
        }
        assert!(open(b"NVC1 something else").unwrap().is_none());
    }

    #[test]
    fn runs_read_one_by_one_as_whole() {
        // Noise, repeats of every distance up to 40, a long same byte, and matches far back.
        let mut x = 1u32;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (x >> 24) as u8
                })
                .collect()
        };
        let mut bytes = noise(5000);
        for d in 1..40 {
            let p = noise(d);
            (0..7 + d % 5).for_each(|_| bytes.extend_from_slice(&p));
        }
        bytes.resize(bytes.len() + 100_000, 7);
        let far = bytes[..4000].to_vec();
        bytes.extend(noise(55_000));
        bytes.extend_from_slice(&far);
        bytes.resize(bytes.len() / 24 * 24, 0);
        let third = bytes.len() / 3;
        let runs = [(third / 2, 0), (third - third / 2, 5), (third, 8), (third - 2, INDICES), (2, INDICES)];
        let packed = pack_runs(&bytes, &runs);
        let mut r = Runs::open(&packed).unwrap().unwrap();
        let mut out = Vec::new();
        for left in (1..5).rev() {
            r.read(&mut out).unwrap();
            assert_eq!(r.left(), left);
        }
        out.extend(r.read_indices().unwrap().iter().flat_map(|i| i.to_le_bytes()));
        assert!(out == bytes);
        assert!(r.read(&mut out).is_err());
        // Cut short or bent: an error or other bytes, never a crash.
        for n in (0..packed.len()).step_by(211) {
            let mut bent = packed.clone();
            bent[n] ^= 0x5a;
            for b in [&packed[..n], &bent] {
                if let Ok(Some(mut r)) = Runs::open(b) {
                    while r.left() > 0 && r.read(&mut Vec::new()).is_ok() {}
                }
            }
        }
        assert!(Runs::open(b"something else, long enough").unwrap().is_none());
    }
}
