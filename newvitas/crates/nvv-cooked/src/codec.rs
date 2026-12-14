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
const FILTER_RUNS: u8 = 254;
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
    let mut out = Vec::with_capacity(payload.len() / 3 + HEADER);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&[filter, 0, 0, 0]);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    compress(payload, &mut out);
    out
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

/// Appends `src` as one LZ4 block. Slow and small (it runs on the PC, once): the longest match
/// at every place, then the cheapest way through them, from the end backwards.
pub fn compress(src: &[u8], out: &mut Vec<u8>) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
