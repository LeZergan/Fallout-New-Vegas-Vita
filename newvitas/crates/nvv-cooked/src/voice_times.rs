// SPDX-License-Identifier: GPL-3.0-or-later
//! Prepared voice timings, from vita/nvv-game/src/prepared_voice.rs
//! (PreparedVoices::response_seconds_in_voice). Store the exact f64 bits per
//! NVVP row. A mismatched index or damaged sidecar falls back to live lookup.
use std::io::{self, Read};
use std::path::Path;

pub const MAX_ROWS: usize = 96 * 1024;
const HEAD: usize = 12 + 257 * 4;
const ROW: usize = 20;
const MAGIC: &[u8] = b"NVT1";

pub(crate) fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

/// Same identification header and final 16 KiB search as gametalk::ogg_seconds.
pub fn duration(bytes: &[u8]) -> Option<f64> {
    let first = bytes.get(..64)?;
    if &first[..4] != b"OggS" {
        return None;
    }
    let packet = 27 + first[26] as usize;
    if first.get(packet..packet + 7)? != b"\x01vorbis" {
        return None;
    }
    let rate = u32::from_le_bytes(first.get(packet + 12..packet + 16)?.try_into().ok()?);
    let tail = &bytes[bytes.len().saturating_sub(16 * 1024)..];
    let at = tail.windows(4).rposition(|w| w == b"OggS")?;
    let granule = i64::from_le_bytes(tail.get(at + 6..at + 14)?.try_into().ok()?);
    (rate > 0 && granule > 0).then(|| granule as f64 / rate as f64)
}

fn count(index: &[u8]) -> Option<usize> {
    if index.get(..8)? != b"NVVP\x02\0\0\0" {
        return None;
    }
    let n = u32::from_le_bytes(index.get(8..12)?.try_into().ok()?) as usize;
    (n <= MAX_ROWS && index.len() == HEAD + n * ROW).then_some(n)
}

pub fn encode(index: &[u8], times: &[u64]) -> io::Result<Vec<u8>> {
    if count(index) != Some(times.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "voice timing count",
        ));
    }
    let mut out = Vec::with_capacity(20 + 8 * times.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&checksum(index).to_le_bytes());
    for t in times {
        out.extend_from_slice(&t.to_le_bytes());
    }
    out.extend_from_slice(&checksum(&out).to_le_bytes());
    Ok(out)
}

fn bounded(path: &Path, max: usize) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = usize::try_from(f.metadata().ok()?.len()).ok()?;
    if len > max {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    bytes.resize(len, 0);
    f.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

pub struct Prepared {
    index: Vec<u8>,
    times: Vec<u8>,
    /// Added to the part numbers (`crate::files::LAYER_PARTS` for a layer's).
    first: u16,
}

impl Prepared {
    /// The plain game's, whatever the layer played has ([`Self::open_layer`]).
    pub fn open(dir: &Path) -> Option<Self> {
        let times = bounded(&crate::files::below(&dir.join("voices.times")), 20 + 8 * MAX_ROWS)?;
        let index = bounded(&crate::files::below(&dir.join("voices.idx")), HEAD + ROW * MAX_ROWS)?;
        Self::checked(index, times)
    }

    /// The voices of the layer played, None without any. Asked before the plain game's: one of
    /// length 0 is gone. Without its times (or with another index's) each lasts as its file says.
    pub fn open_layer(dir: &Path) -> Option<Self> {
        let at = dir.join("voices.idx");
        if !crate::files::layer_has(&at) {
            return None;
        }
        let index = bounded(&crate::files::at(&at), HEAD + ROW * MAX_ROWS)?;
        let times = dir.join("voices.times");
        let times = if crate::files::layer_has(&times) { bounded(&crate::files::at(&times), 20 + 8 * MAX_ROWS) } else { None };
        let timed = times.and_then(|t| Self::checked(index.clone(), t));
        let mut p = match timed {
            Some(p) => p,
            None => {
                let none = encode(&index, &vec![0; count(&index)?]).ok()?;
                Self::checked(index, none)?
            }
        };
        p.first = crate::files::LAYER_PARTS;
        Some(p)
    }

    fn checked(index: Vec<u8>, times: Vec<u8>) -> Option<Self> {
        let n = count(&index)?;
        if times.len() != 20 + 8 * n
            || times.get(..4)? != MAGIC
            || times[4..12] != checksum(&index).to_le_bytes()
            || times[12 + 8 * n..] != checksum(&times[..12 + 8 * n]).to_le_bytes()
        {
            return None;
        }
        let mut start = 0;
        for (bucket, pair) in index[12..HEAD].windows(8).step_by(4).enumerate() {
            let a = u32::from_le_bytes(pair[..4].try_into().ok()?) as usize;
            let z = u32::from_le_bytes(pair[4..].try_into().ok()?) as usize;
            if a != start || z < a || z > n {
                return None;
            }
            let mut last = None;
            for row in index[HEAD + a * ROW..HEAD + z * ROW].chunks_exact(ROW) {
                let key = u64::from_le_bytes(row[..8].try_into().ok()?);
                if row[0] as usize != bucket || last.is_some_and(|prev| prev >= key) {
                    return None;
                }
                last = Some(key);
            }
            start = z;
        }
        (start == n).then_some(Self { index, times, first: 0 })
    }

    pub fn find(&self, key: u64) -> Option<(u16, u32, u32, Option<f64>)> {
        let b = 12 + (key as u8 as usize) * 4;
        let mut a = u32::from_le_bytes(self.index[b..b + 4].try_into().ok()?) as usize;
        let mut z = u32::from_le_bytes(self.index[b + 4..b + 8].try_into().ok()?) as usize;
        while a < z {
            let mid = (a + z) / 2;
            let row = &self.index[HEAD + mid * ROW..HEAD + (mid + 1) * ROW];
            let h = u64::from_le_bytes(row[..8].try_into().ok()?);
            if h < key {
                a = mid + 1;
                continue;
            }
            if h > key {
                z = mid;
                continue;
            }
            let t = f64::from_le_bytes(self.times[12 + mid * 8..20 + mid * 8].try_into().ok()?);
            return Some((
                u16::from_le_bytes(row[8..10].try_into().ok()?).saturating_add(self.first),
                u32::from_le_bytes(row[12..16].try_into().ok()?),
                u32::from_le_bytes(row[16..20].try_into().ok()?),
                (t.is_finite() && t > 0.0).then_some(t),
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_pack_offsets_and_durations_or_fallback() {
        let mut index = b"NVVP\x02\0\0\0\x02\0\0\0".to_vec();
        for b in 0..=256 {
            index.extend_from_slice(&(if b > 1 { 2u32 } else { 0 }).to_le_bytes());
        }
        for key in [1u64, 257] {
            index.extend_from_slice(&key.to_le_bytes());
            for v in [3u32, 99, 123] {
                index.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut ogg = vec![0; 120];
        ogg[..4].copy_from_slice(b"OggS");
        ogg[27..34].copy_from_slice(b"\x01vorbis");
        ogg[39..43].copy_from_slice(&44100u32.to_le_bytes());
        ogg[80..84].copy_from_slice(b"OggS");
        ogg[86..94].copy_from_slice(&123456i64.to_le_bytes());
        let exact = 123456.0f64 / 44100.0;
        assert_eq!(duration(&ogg), Some(exact));
        let times = encode(&index, &[0, exact.to_bits()]).unwrap();
        let p = Prepared::checked(index.clone(), times.clone()).unwrap();
        assert_eq!(p.find(257), Some((3, 99, 123, Some(exact))));
        assert_eq!(p.find(1), Some((3, 99, 123, None)));
        assert_eq!(p.find(513), None);
        assert!(Prepared::checked(index.clone(), times[..15].to_vec()).is_none());
        index[HEAD + 12] ^= 1;
        assert!(Prepared::checked(index.clone(), times).is_none());
        index[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        let bad = encode(&index, &[0, 0]).unwrap();
        assert!(Prepared::checked(index, bad).is_none());
    }
}
