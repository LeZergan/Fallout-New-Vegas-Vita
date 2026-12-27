// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Zip files, read here: Windows' `tar` refuses one whose name, or a name inside, has letters the PC's own code
//! page lacks (a Russian readme on an English Windows), and with it a whole translation (2026-12-25).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The most files taken from one archive, and the largest list of them.
const MOST_FILES: u64 = 500_000;
const MOST_LIST: u64 = 256 << 20;
/// The largest single file (an archive of the game's format ends at 2 GiB).
const MOST_BYTES: u64 = 4 << 30;

fn u16_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?)))
}
fn u32_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    flags: u64,
    method: u64,
    crc: u64,
    packed: u64,
    pub size: u64,
    at: u64,
}

fn read_at(f: &mut File, at: u64, len: u64) -> Result<Vec<u8>, String> {
    f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    f.take(len).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 == len { Ok(out) } else { Err("it ends too early (not downloaded whole?)".into()) }
}

/// A name's bytes as text: UTF-8 when the archive says so or it reads as such, else the code page of the
/// console, in which old packers wrote.
fn name_text(bytes: &[u8], extra: &[u8]) -> String {
    // Info-ZIP's Unicode name (extra field 0x7075: version, checksum, name).
    let mut p = 0;
    while let (Some(id), Some(n)) = (u16_at(extra, p), u16_at(extra, p + 2)) {
        let body = extra.get(p + 4..p + 4 + n as usize).unwrap_or_default();
        if let (0x7075, Some(s)) = (id, body.get(5..).and_then(|b| std::str::from_utf8(b).ok()).filter(|s| !s.is_empty())) {
            return s.to_string();
        }
        p += 4 + n as usize;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => console_text(bytes),
    }
}

#[cfg(windows)]
pub fn console_text(bytes: &[u8]) -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(page: u32, flags: u32, from: *const u8, len: i32, to: *mut u16, room: i32) -> i32;
    }
    let mut wide = vec![0u16; bytes.len() + 1];
    // SAFETY: both lengths are those of the slices; 1 is CP_OEMCP.
    let n = unsafe { MultiByteToWideChar(1, 0, bytes.as_ptr(), bytes.len() as i32, wide.as_mut_ptr(), wide.len() as i32) };
    if n <= 0 { String::from_utf8_lossy(bytes).into_owned() } else { String::from_utf16_lossy(&wide[..n as usize]) }
}

#[cfg(not(windows))]
pub fn console_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Where `name` goes under the folder: None for a folder, and for one that would lead outside it.
pub fn inside(name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    if name.ends_with('/') || name.starts_with('/') || name.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in name.split('/').filter(|p| !p.is_empty() && *p != ".") {
        // Windows drops dots and spaces at a name's end: ".. " would be "..".
        let part: String = part.chars().map(|c| if c.is_control() || "<>\"|?*".contains(c) { '_' } else { c }).collect();
        let part = part.trim_end_matches(['.', ' ']);
        if part.is_empty() {
            return None;
        }
        out.push(part);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn entries(f: &mut File) -> Result<Vec<Entry>, String> {
    let bad = || "its list of files does not read".to_string();
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let from = len.saturating_sub(22 + 0xFFFF);
    let tail = read_at(f, from, len - from)?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|&i| tail[i..].starts_with(b"PK\x05\x06")).ok_or("it is no zip file, or not whole")?;
    let (mut count, mut size, mut at) = (u16_at(&tail, end + 10).ok_or_else(bad)?, u32_at(&tail, end + 12).ok_or_else(bad)?, u32_at(&tail, end + 16).ok_or_else(bad)?);
    if count == 0xFFFF || size == 0xFFFF_FFFF || at == 0xFFFF_FFFF {
        // Zip64: its end record is named by a locator right before this one.
        if let Some(loc) = end.checked_sub(20).filter(|&l| tail[l..].starts_with(b"PK\x06\x07")) {
            let rec = read_at(f, u64_at(&tail, loc + 8).ok_or_else(bad)?, 56)?;
            if !rec.starts_with(b"PK\x06\x06") {
                return Err(bad());
            }
            (count, size, at) = (u64_at(&rec, 32).ok_or_else(bad)?, u64_at(&rec, 40).ok_or_else(bad)?, u64_at(&rec, 48).ok_or_else(bad)?);
        }
    }
    if count > MOST_FILES || size > MOST_LIST {
        return Err(format!("it lists too many files ({count})"));
    }
    let list = read_at(f, at, size)?;
    let (mut out, mut p) = (Vec::new(), 0usize);
    for _ in 0..count {
        if !list.get(p..).is_some_and(|l| l.starts_with(b"PK\x01\x02")) {
            return Err(bad());
        }
        let short = |i: usize| u16_at(&list, p + i).ok_or_else(bad);
        let long = |i: usize| u32_at(&list, p + i).ok_or_else(bad);
        let (n, x, c) = (short(28)? as usize, short(30)? as usize, short(32)? as usize);
        let name = list.get(p + 46..p + 46 + n).ok_or_else(bad)?;
        let extra = list.get(p + 46 + n..p + 46 + n + x).ok_or_else(bad)?;
        let (mut packed, mut size, mut at) = (long(20)?, long(24)?, long(42)?);
        // Zip64's field holds, in this order, only the numbers that did not fit.
        let mut q = 0;
        while let (Some(id), Some(l)) = (u16_at(extra, q), u16_at(extra, q + 2)) {
            if id == 1 {
                let mut r = q + 4;
                for v in [&mut size, &mut packed, &mut at] {
                    if *v == 0xFFFF_FFFF {
                        *v = u64_at(extra, r).ok_or_else(bad)?;
                        r += 8;
                    }
                }
            }
            q += 4 + l as usize;
        }
        out.push(Entry { name: name_text(name, extra), flags: short(8)?, method: short(10)?, crc: long(16)?, packed, size, at });
        p += 46 + n + x + c;
    }
    Ok(out)
}

fn crc(bytes: &[u8]) -> u64 {
    let table: [u32; 256] = std::array::from_fn(|i| (0..8).fold(i as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }));
    u64::from(!bytes.iter().fold(!0u32, |c, &b| c >> 8 ^ table[((c ^ u32::from(b)) & 0xFF) as usize]))
}

/// The files in `zip`.
pub fn list(zip: &Path) -> Result<Vec<Entry>, String> {
    let mut list = entries(&mut File::open(zip).map_err(|e| e.to_string())?)?;
    list.iter_mut().for_each(|e| e.name = e.name.replace('\\', "/"));
    list.retain(|e| !e.name.ends_with('/'));
    Ok(list)
}

/// Unpacks the file `e` of `zip` to `to`, piece by piece: an archive of the game would not fit in the memory of every
/// PC. It is put in place when it is whole and its checksum right.
pub fn one(zip: &Path, e: &Entry, to: &Path) -> Result<(), String> {
    let wrong = |why: &str| format!("{}: {why}", e.name);
    if e.flags & 1 != 0 || !matches!(e.method, 0 | 8) {
        return Err(wrong("packed in a way not read here; unpack it with 7-Zip"));
    }
    let io = |w: std::io::Error| wrong(&w.to_string());
    let mut f = File::open(zip).map_err(io)?;
    let head = read_at(&mut f, e.at, 30).map_err(|w| wrong(&w))?;
    if !head.starts_with(b"PK\x03\x04") {
        return Err(wrong("not where the list says"));
    }
    f.seek(SeekFrom::Start(e.at + 30 + u16_at(&head, 26).unwrap_or(0) + u16_at(&head, 28).unwrap_or(0))).map_err(io)?;
    let raw = std::io::BufReader::with_capacity(1 << 20, f.take(e.packed));
    let mut from: Box<dyn Read> = if e.method == 0 { Box::new(raw) } else { Box::new(flate2::bufread::DeflateDecoder::new(raw)) };
    std::fs::create_dir_all(to.parent().unwrap_or(Path::new("."))).map_err(io)?;
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let write = || -> Result<(), String> {
        let mut out = File::create(&part).map_err(io)?;
        let (mut sum, mut size, mut piece) = (flate2::Crc::new(), 0u64, vec![0u8; 1 << 20]);
        loop {
            let n = from.read(&mut piece).map_err(|_| wrong("damaged (download it again)"))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > e.size {
                break;
            }
            sum.update(&piece[..n]);
            std::io::Write::write_all(&mut out, &piece[..n]).map_err(io)?;
        }
        if size != e.size || u64::from(sum.sum()) != e.crc {
            return Err(wrong("damaged (download it again)"));
        }
        Ok(())
    };
    let done = { let mut write = write; write() }.and_then(|()| std::fs::rename(&part, to).map_err(io));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// Unpacks `zip` into `dir`. Ok(false): packed in a way not read here (nothing is written), for another unpacker.
pub fn unpack(zip: &Path, dir: &Path) -> Result<bool, String> {
    let mut f = File::open(zip).map_err(|e| e.to_string())?;
    let list = entries(&mut f)?;
    // Bit 0: with a password.
    if list.iter().any(|e| e.flags & 1 != 0 || !matches!(e.method, 0 | 8)) {
        return Ok(false);
    }
    for e in &list {
        let Some(rel) = inside(&e.name) else { continue };
        let wrong = |why: &str| format!("{}: {why}", e.name);
        if e.size > MOST_BYTES || e.packed > MOST_BYTES {
            return Err(wrong("too large"));
        }
        let head = read_at(&mut f, e.at, 30).map_err(|w| wrong(&w))?;
        if !head.starts_with(b"PK\x03\x04") {
            return Err(wrong("not where the list says"));
        }
        let skip = 30 + u16_at(&head, 26).unwrap_or(0) + u16_at(&head, 28).unwrap_or(0);
        let packed = read_at(&mut f, e.at + skip, e.packed).map_err(|w| wrong(&w))?;
        let bytes = if e.method == 0 { packed } else { fnv_inflate::inflate_raw(&packed, e.size as usize, e.size as usize).map_err(|w| wrong(&w.to_string()))?.0 };
        if bytes.len() as u64 != e.size || crc(&bytes) != e.crc {
            return Err(wrong("damaged (download it again)"));
        }
        let to = dir.join(rel);
        std::fs::create_dir_all(to.parent().unwrap_or(dir)).and_then(|()| std::fs::write(&to, bytes)).map_err(|w| wrong(&w.to_string()))?;
    }
    Ok(true)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A zip of stored files (name's bytes, contents), as a packer writes it.
    pub fn stored(files: &[(&[u8], &[u8])]) -> Vec<u8> {
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for (name, body) in files {
            let at = out.len() as u32;
            let mut common = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            common.extend((crc(body) as u32).to_le_bytes());
            common.extend((body.len() as u32).to_le_bytes());
            common.extend((body.len() as u32).to_le_bytes());
            common.extend((name.len() as u16).to_le_bytes());
            common.extend([0, 0]);
            out.extend(b"PK\x03\x04");
            out.extend(&common);
            out.extend(*name);
            out.extend(*body);
            list.extend(b"PK\x01\x02\x14\0");
            list.extend(&common);
            list.extend([0; 10]);
            list.extend(at.to_le_bytes());
            list.extend(*name);
        }
        let at = out.len() as u32;
        out.extend(&list);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn names_in_any_letters_are_unpacked_and_none_leads_outside() {
        let top = std::env::temp_dir().join(format!("nvv-unzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let dir = top.join("в папке");
        std::fs::create_dir_all(&dir).unwrap();
        let zip = top.join("Русский перевод.zip");
        // The third name is "мод" as DOS wrote it (866): some name on every PC, and no failure.
        let files: [(&[u8], &[u8]); 5] = [("Прочти меня.txt".as_bytes(), b"a"), (b"Data\\textures\\b.dds", b"bb"), (b"\xAC\xAE\xA4.txt", b"c"), (b"../out.txt", b"no"), (b"C:/out.txt", b"no")];
        std::fs::write(&zip, stored(&files)).unwrap();
        assert_eq!(unpack(&zip, &dir), Ok(true));
        assert_eq!(std::fs::read(dir.join("Прочти меня.txt")).unwrap(), b"a");
        assert_eq!(std::fs::read(dir.join("Data/textures/b.dds")).unwrap(), b"bb");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        assert!(!top.join("out.txt").exists());
        // One byte wrong, and cut short.
        let mut b = stored(&files);
        let at = b.windows(2).position(|w| w == b"bb").unwrap();
        b[at] = b'x';
        std::fs::write(&zip, &b).unwrap();
        assert!(unpack(&zip, &dir).unwrap_err().contains("damaged"));
        std::fs::write(&zip, &b[..b.len() - 30]).unwrap();
        assert!(unpack(&zip, &dir).is_err());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn checksum_as_the_format_has_it() {
        assert_eq!(crc(b"123456789"), 0xCBF4_3926);
    }
}
