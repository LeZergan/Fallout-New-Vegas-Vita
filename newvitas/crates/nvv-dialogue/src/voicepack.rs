//! The voice pack: packs the cooked voice files (`cooked/voice/xx/<hash>.ogg`, from
//! `nvv-voices` and `nvv-dialogue`) into a few big files: the Vita's FTP spends about a
//! second on each small file (51,582 voice files would take hours), and a single 1.3 GB file
//! was cut off by the Vita twice (2026-11-28), so the data goes in 32 MiB parts
//! (`cooked/voice/voices.000`, `.001`, ...; a voice never straddles two) with an index,
//! `cooked/voice/voices.idx`.
//!
//! Existing entries in `voices.idx` are merged with any new/updated loose `.ogg` files on
//! disk; packed loose files (and empty shard folders) are deleted once verified unless
//! `--keep-loose` is passed.
//!
//! Index format (little endian): `NVVP`, version 2 (u32), entry count (u32), 257 u32 bucket
//! starts (entries whose hash's low byte is b are `start[b]..start[b + 1]`), then the entries
//! sorted by (low byte, hash), each hash (u64), part (u16), padding (u16), offset in the part
//! (u32), length (u32).
//!
//! Optional voices.times holds the exact Vorbis durations in index order.
//! `--times` writes only that, for a pack made before it: without it the game opens and
//! reads a part on the frame for every line said (6-7 ms, Vita3K 2026-12-23).

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const PART_BYTES: u64 = 32 << 20;
const HEADER_BYTES: usize = 12 + 257 * 4;
const ENTRY_BYTES: usize = 20;

#[derive(Clone, Copy)]
struct OldEntry {
    hash: u64,
    part: u16,
    offset: u32,
    len: u32,
}

/// Where a voice's bytes come from.
enum Source {
    /// A path of the game's archives.
    Game(String),
    Loose(PathBuf, u64),
    Packed(OldEntry),
}

pub struct Stats {
    pub count: usize,
    pub total_bytes: u64,
    pub parts: usize,
    pub idx_bytes: usize,
    pub cleaned: usize,
    /// The game's own that could not be read (left out).
    pub unread: usize,
}

fn parse_existing_index(voice: &Path) -> Option<(Vec<OldEntry>, usize)> {
    let bytes = std::fs::read(voice.join("voices.idx")).ok()?;
    if bytes.len() < HEADER_BYTES || &bytes[0..4] != b"NVVP" || u32::from_le_bytes(bytes[4..8].try_into().ok()?) != 2 {
        return None;
    }
    let n = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let body = bytes.get(HEADER_BYTES..HEADER_BYTES + n * ENTRY_BYTES)?;
    let mut entries = Vec::with_capacity(n);
    let mut max_parts = 0usize;
    for c in body.chunks_exact(ENTRY_BYTES) {
        let part = u16::from_le_bytes(c[8..10].try_into().unwrap());
        max_parts = max_parts.max(part as usize + 1);
        entries.push(OldEntry {
            hash: u64::from_le_bytes(c[0..8].try_into().unwrap()),
            part,
            offset: u32::from_le_bytes(c[12..16].try_into().unwrap()),
            len: u32::from_le_bytes(c[16..20].try_into().unwrap()),
        });
    }
    Some((entries, max_parts))
}

/// The names in a voice pack.
pub fn names(voice: &Path) -> HashSet<u64> {
    parse_existing_index(voice).map(|(e, _)| e.iter().map(|e| e.hash).collect()).unwrap_or_default()
}

/// Packs the loose voices, those already packed, and `game`'s (hash and archive path), each read with `read`: the
/// loose file wins, then the game's.
pub fn pack_voices(voice: &Path, clean_loose: bool, game: Vec<(u64, String)>, read: &(dyn Fn(&str) -> Option<Vec<u8>> + Sync)) -> io::Result<Stats> {
    std::fs::create_dir_all(voice)?;
    let existing = parse_existing_index(voice);
    let old_parts = existing.as_ref().map_or(0, |(_, p)| *p);

    let mut loose: Vec<(u64, PathBuf, u64)> = Vec::new();
    let mut shards: Vec<PathBuf> = Vec::new();
    for shard in std::fs::read_dir(voice)?.flatten() {
        if !shard.path().is_dir() {
            continue;
        }
        shards.push(shard.path());
        for f in std::fs::read_dir(shard.path())?.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            let Some(h) = name.strip_suffix(".ogg").and_then(|h| u64::from_str_radix(h, 16).ok()) else { continue };
            loose.push((h, f.path(), f.metadata().map_or(0, |m| m.len())));
        }
    }
    loose.sort_by_key(|f| (f.0 & 0xFF, f.0));
    loose.dedup_by_key(|f| f.0);

    let mut named: HashSet<u64> = loose.iter().map(|(h, _, _)| *h).collect();
    let mut items: Vec<(u64, Source)> = loose.iter().map(|(h, p, l)| (*h, Source::Loose(p.clone(), *l))).collect();
    items.extend(game.into_iter().filter(|(h, _)| named.insert(*h)).map(|(h, p)| (h, Source::Game(p))));
    if let Some((old_entries, _)) = &existing {
        items.extend(old_entries.iter().filter(|e| named.insert(e.hash)).map(|&e| (e.hash, Source::Packed(e))));
    }
    items.sort_by_key(|f| (f.0 & 0xFF, f.0));

    let readers = (0..old_parts).map(|p| std::fs::File::open(voice.join(format!("voices.{p:03}"))).map(Mutex::new)).collect::<io::Result<Vec<_>>>()?;
    let fetch = |(_, src): &(u64, Source)| -> io::Result<Option<(Vec<u8>, u64)>> {
        let bytes = match src {
            Source::Game(path) => match read(path) {
                Some(b) => b,
                None => return Ok(None),
            },
            Source::Loose(path, expected) => {
                let b = std::fs::read(path)?;
                if b.len() as u64 != *expected {
                    return Err(io::Error::other(format!("{} changed size", path.display())));
                }
                b
            }
            Source::Packed(e) => {
                let mut f = readers[e.part as usize].lock().unwrap();
                f.seek(SeekFrom::Start(e.offset as u64))?;
                let mut b = vec![0u8; e.len as usize];
                f.read_exact(&mut b)?;
                b
            }
        };
        let time = nvv_cooked::voice_times::duration(&bytes).unwrap_or_default().to_bits();
        Ok(Some((bytes, time)))
    };
    let mut place: Vec<(u64, u16, u32, u32)> = Vec::with_capacity(items.len());
    let mut timings = Vec::with_capacity(items.len());
    let mut unread = 0;
    let mut total = 0u64;
    let mut staged: Vec<(u16, PathBuf)> = Vec::new();
    let mut current: Option<(io::BufWriter<std::fs::File>, u64)> = None;
    // Read many at once, written in order; a batch at a time, so that memory stays small.
    for batch in items.chunks(1024) {
        for ((h, _), got) in batch.iter().zip(nvv_cook::shared::each(batch, &fetch)) {
            let Some((bytes, time)) = got? else {
                unread += 1;
                continue;
            };
            let len = bytes.len() as u64;
            if current.as_ref().is_none_or(|(_, off)| *off > 0 && *off + len > PART_BYTES) {
                if let Some((mut w, _)) = current.take() {
                    w.flush()?;
                }
                let p = u16::try_from(staged.len()).map_err(|_| io::Error::other("too many voices"))?;
                let tmp = voice.join(format!("voices.{p:03}.new"));
                current = Some((io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?), 0));
                staged.push((p, tmp));
            }
            let (w, off) = current.as_mut().unwrap();
            w.write_all(&bytes)?;
            place.push((*h, staged.len() as u16 - 1, *off as u32, len as u32));
            *off += len;
            total += len;
            timings.push(time);
        }
    }
    if let Some((mut w, _)) = current.take() {
        w.flush()?;
    }
    // Every file is closed before the renames (Windows).
    drop(readers);
    let part_count = staged.len();
    let n = place.len();

    let mut starts = [0u32; 257];
    for (h, ..) in &place {
        starts[(*h & 0xFF) as usize + 1] += 1;
    }
    for b in 1..257 {
        starts[b] += starts[b - 1];
    }
    let mut idx: Vec<u8> = Vec::with_capacity(HEADER_BYTES + n * ENTRY_BYTES);
    idx.extend_from_slice(b"NVVP");
    idx.extend_from_slice(&2u32.to_le_bytes());
    idx.extend_from_slice(&(n as u32).to_le_bytes());
    for s in starts {
        idx.extend_from_slice(&s.to_le_bytes());
    }
    for (h, p, o, len) in &place {
        idx.extend_from_slice(&h.to_le_bytes());
        idx.extend_from_slice(&p.to_le_bytes());
        idx.extend_from_slice(&0u16.to_le_bytes());
        idx.extend_from_slice(&o.to_le_bytes());
        idx.extend_from_slice(&len.to_le_bytes());
    }

    for (p, tmp) in staged {
        let dst = voice.join(format!("voices.{p:03}"));
        if dst.exists() {
            let _ = std::fs::remove_file(&dst);
        }
        std::fs::rename(&tmp, &dst)?;
    }
    for stale in part_count..old_parts {
        let _ = std::fs::remove_file(voice.join(format!("voices.{stale:03}")));
    }
    let idx_tmp = voice.join("voices.idx.tmp");
    std::fs::write(&idx_tmp, &idx)?;
    let idx_dst = voice.join("voices.idx");
    if idx_dst.exists() {
        let _ = std::fs::remove_file(&idx_dst);
    }
    std::fs::rename(&idx_tmp, &idx_dst)?;

    // Derived only. Old versions still see an unchanged NVVP v2 index.
    if n <= nvv_cooked::voice_times::MAX_ROWS {
        std::fs::write(voice.join("voices.times"), nvv_cooked::voice_times::encode(&idx, &timings)?)?;
    }
    let mut cleaned = 0usize;
    if clean_loose && !loose.is_empty() {
        let verified = parse_existing_index(voice).is_some_and(|(e, _)| e.len() == n);
        if verified {
            for (_, path, _) in &loose {
                if std::fs::remove_file(path).is_ok() {
                    cleaned += 1;
                }
            }
            for shard in shards {
                let _ = std::fs::remove_dir(&shard);
            }
        }
    }

    Ok(Stats { count: n, total_bytes: total, parts: part_count, idx_bytes: idx.len(), cleaned, unread })
}

/// `voices.times` for the pack as it stands; how many lines have a length.
pub fn write_times(voice: &Path) -> io::Result<(usize, usize)> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let (entries, parts) = parse_existing_index(voice).ok_or_else(|| bad("no pack index"))?;
    if entries.len() > nvv_cooked::voice_times::MAX_ROWS {
        return Err(bad("more lines than the table holds"));
    }
    let mut files = (0..parts).map(|p| std::fs::File::open(voice.join(format!("voices.{p:03}")))).collect::<io::Result<Vec<_>>>()?;
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| (entries[i].part, entries[i].offset));
    let mut times = vec![0u64; entries.len()];
    for i in order {
        let e = entries[i];
        let mut bytes = vec![0u8; e.len as usize];
        let f = &mut files[e.part as usize];
        f.seek(SeekFrom::Start(e.offset as u64))?;
        f.read_exact(&mut bytes)?;
        times[i] = nvv_cooked::voice_times::duration(&bytes).unwrap_or_default().to_bits();
    }
    let idx = std::fs::read(voice.join("voices.idx"))?;
    std::fs::write(voice.join("voices.times"), nvv_cooked::voice_times::encode(&idx, &times)?)?;
    if nvv_cooked::voice_times::Prepared::open(voice).is_none() {
        return Err(bad("the table does not read back"));
    }
    Ok((entries.len(), times.iter().filter(|&&t| t != 0).count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_packed(voice: &Path, hash: u64) -> Option<Vec<u8>> {
        let (entries, _) = parse_existing_index(voice)?;
        let e = entries.into_iter().find(|e| e.hash == hash)?;
        let mut f = std::fs::File::open(voice.join(format!("voices.{:03}", e.part))).ok()?;
        f.seek(SeekFrom::Start(e.offset as u64)).ok()?;
        let mut b = vec![0u8; e.len as usize];
        f.read_exact(&mut b).ok()?;
        Some(b)
    }

    #[test]
    fn clean_and_incremental_voice_merge() {
        let voice = std::env::temp_dir().join(format!("nvv_voicepak_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&voice);
        std::fs::create_dir_all(voice.join("01")).unwrap();
        std::fs::create_dir_all(voice.join("02")).unwrap();
        std::fs::write(voice.join("01").join("0000000000000001.ogg"), b"voice_one").unwrap();
        std::fs::write(voice.join("02").join("0000000000000002.ogg"), b"voice_two").unwrap();

        let s1 = pack_voices(&voice, true, Vec::new(), &|_| None).unwrap();
        assert_eq!((s1.count, s1.cleaned, s1.parts), (2, 2, 1));
        assert!(!voice.join("01").exists());
        assert!(!voice.join("02").exists());

        // Incremental recook: overwrite hash 2 and add hash 3, keeping hash 1 from the pack.
        std::fs::create_dir_all(voice.join("02")).unwrap();
        std::fs::create_dir_all(voice.join("03")).unwrap();
        std::fs::write(voice.join("02").join("0000000000000002.ogg"), b"voice_two_v2").unwrap();
        std::fs::write(voice.join("03").join("0000000000000003.ogg"), b"voice_three").unwrap();

        let s2 = pack_voices(&voice, true, Vec::new(), &|_| None).unwrap();
        assert_eq!((s2.count, s2.cleaned, s2.parts), (3, 2, 1));
        assert_eq!(read_packed(&voice, 1).as_deref(), Some(&b"voice_one"[..]));
        assert_eq!(read_packed(&voice, 2).as_deref(), Some(&b"voice_two_v2"[..]));
        // The table alone, made anew from the pack, is the same.
        let packed = std::fs::read(voice.join("voices.times")).unwrap();
        std::fs::remove_file(voice.join("voices.times")).unwrap();
        write_times(&voice).unwrap();
        assert_eq!(std::fs::read(voice.join("voices.times")).unwrap(), packed);
        let timings = nvv_cooked::voice_times::Prepared::open(&voice).unwrap();
        assert_eq!(timings.find(3), Some((0, 21, 11, None)));
        assert_eq!(read_packed(&voice, 3).as_deref(), Some(&b"voice_three"[..]));
        // The game's own, straight from its archives: 3 anew, 4 added, 1 and 2 kept.
        let game = vec![(3, "three".to_string()), (4, "four".to_string())];
        let s3 = pack_voices(&voice, true, game, &|p| Some(p.as_bytes().to_vec())).unwrap();
        assert_eq!((s3.count, s3.cleaned), (4, 0));
        let all: Vec<_> = (1..5).map(|h| read_packed(&voice, h).unwrap()).collect();
        assert_eq!(all, [&b"voice_one"[..], b"voice_two_v2", b"three", b"four"]);
        // One that can not be read is left out, and said.
        let s4 = pack_voices(&voice, true, vec![(5, "x".into())], &|_| None).unwrap();
        assert_eq!((s4.count, s4.unread), (4, 1));
        let _ = std::fs::remove_dir_all(&voice);
    }
}
