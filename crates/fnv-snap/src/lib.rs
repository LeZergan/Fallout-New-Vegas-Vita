//! A complete binary snapshot of built game data: what `FormStore`, `RefTable` and
//! `GameData` hold after their build, written on a PC and read back on a machine that has
//! not the memory to build them (the PS Vita, New Vitas). Unlike the serde derives the JSON
//! reports use, which skip fields on purpose, `#[derive(Snap)]` writes every field.
//!
//! The format: integers and lengths as LEB128 varints (signed ones zig-zagged), floats as
//! their little-endian bits, strings as a length and UTF-8 bytes, sequences and maps as a
//! length and their items (maps in their iteration order: a `HashMap` read back holds the
//! same entries). The values say nothing of their types: [`shape`] writes those before them, for
//! data that programs with other versions of the types read too.

pub mod shape;

pub use fnv_snap_derive::Snap;
pub use shape::{Kind, Shape, Shapes};

// The derive names `::fnv_snap`; inside this crate that is itself.
extern crate self as fnv_snap;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hash};
use std::rc::Rc;
use std::sync::Arc;

/// Whether a `HashMap` or `HashSet` is written in the order of its keys' bytes: the same contents then give the
/// same bytes in every run (what a cook makes; it costs a sort, which a machine writing for itself need not pay).
static SORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn sorted(on: bool) {
    SORTED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Writes `len` entries, each its key and what `value` adds, in [`SORTED`]'s order.
fn put_unordered<'a, K: Snap + 'a, V: 'a>(w: &mut Vec<u8>, len: usize, entries: impl Iterator<Item = (&'a K, V)>, value: impl Fn(V, &mut Vec<u8>)) {
    put_len(w, len);
    if !SORTED.load(std::sync::atomic::Ordering::Relaxed) {
        for (k, v) in entries {
            k.put(w);
            value(v, w);
        }
        return;
    }
    let mut all: Vec<(Vec<u8>, V)> = entries
        .map(|(k, v)| {
            let mut key = Vec::new();
            k.put(&mut key);
            (key, v)
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    for (k, v) in all {
        w.extend_from_slice(&k);
        value(v, w);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl Error {
    pub fn new(s: impl Into<String>) -> Error {
        Error(s.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "snapshot: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// Where a snapshot is read from: a slice in memory, or a stream read a piece at a time
/// (a file on a machine short of memory: only a small window of it is held).
pub struct Reader<'a> {
    slice: &'a [u8],
    src: Option<Box<dyn std::io::Read + 'a>>,
    window: Vec<u8>,
    pub pos: usize,
    /// Bytes of a stream before the window.
    before: u64,
    /// The last few texts given out by [`Reader::shared`].
    texts: Vec<Arc<str>>,
}

/// How many texts [`Reader::shared`] looks through.
const TEXTS: usize = 8;

/// How much a stream is read at a time.
const CHUNK: usize = 64 * 1024;

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Reader<'a> {
        Reader { slice: buf, src: None, window: Vec::new(), pos: 0, before: 0, texts: Vec::new() }
    }

    /// A reader over a stream (wrap a file in nothing: it is read in pieces here).
    pub fn stream(src: impl std::io::Read + 'a) -> Reader<'a> {
        Reader { slice: &[], src: Some(Box::new(src)), window: Vec::with_capacity(CHUNK), pos: 0, before: 0, texts: Vec::new() }
    }

    /// Bytes read so far (a stream's position).
    pub fn read(&self) -> u64 {
        self.before + self.pos as u64
    }

    /// What is at hand without asking the stream.
    #[inline]
    fn at_hand(&self) -> &[u8] {
        let all = if self.src.is_some() { &self.window[..] } else { self.slice };
        all.get(self.pos..).unwrap_or_default()
    }

    /// A text many values have (a file's name), kept once: one of the last few read is given
    /// again without a block of its own.
    pub fn shared(&mut self) -> Result<Arc<str>, Error> {
        let n = get_len(self)?;
        let mut texts = std::mem::take(&mut self.texts);
        let text = self.take(n).and_then(|b| {
            if let Some(k) = texts.iter().position(|t| t.as_bytes() == b) {
                return Ok(texts[k].clone());
            }
            let t: Arc<str> = Arc::from(std::str::from_utf8(b).map_err(|_| Error::new("bad UTF-8"))?);
            if texts.len() == TEXTS {
                texts.remove(0);
            }
            texts.push(t.clone());
            Ok(t)
        });
        self.texts = texts;
        text
    }

    /// Passes over a text or bytes with their length.
    pub fn skip(&mut self) -> Result<(), Error> {
        let n = get_len(self)?;
        self.take(n).map(|_| ())
    }

    pub fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let Some(src) = self.src.as_mut() else {
            let end = self.pos.checked_add(n).filter(|&e| e <= self.slice.len()).ok_or_else(|| Error::new(format!("{n} bytes past the end at {}", self.pos)))?;
            let s = &self.slice[self.pos..end];
            self.pos = end;
            return Ok(s);
        };
        if self.window.len() - self.pos < n {
            self.window.drain(..self.pos);
            self.before += self.pos as u64;
            self.pos = 0;
            while self.window.len() < n {
                let have = self.window.len();
                let want = (n - have).max(CHUNK);
                self.window.resize(have + want, 0);
                let got = src.read(&mut self.window[have..]).map_err(|e| Error::new(e.to_string()))?;
                self.window.truncate(have + got);
                if got == 0 {
                    return Err(Error::new(format!("{n} bytes past the end at {}", self.before)));
                }
            }
        }
        let s = &self.window[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    #[inline]
    fn byte(&mut self) -> Result<u8, Error> {
        if let Some(&b) = self.at_hand().first() {
            self.pos += 1;
            return Ok(b);
        }
        Ok(self.take(1)?[0])
    }

    /// Whether everything was read (a stream: nothing left in it).
    pub fn at_end(&mut self) -> bool {
        match self.src.as_mut() {
            None => self.pos == self.slice.len(),
            Some(src) => self.pos == self.window.len() && matches!(src.read(&mut [0u8; 1]), Ok(0)),
        }
    }
}

/// Reads a `T` from all of a stream (a file read in pieces).
pub fn from_reader<T: Snap>(src: impl std::io::Read) -> Result<T, Error> {
    let mut r = Reader::stream(src);
    let v = T::get(&mut r)?;
    if !r.at_end() {
        return Err(Error::new(format!("bytes left over after {}", r.read())));
    }
    Ok(v)
}

pub trait Snap: Sized {
    fn put(&self, w: &mut Vec<u8>);
    fn get(r: &mut Reader) -> Result<Self, Error>;
    /// What [`Snap::put`] writes.
    fn shape(s: &mut Shapes) -> Shape;

    /// `n` of them one after another (bytes: in one copy).
    fn get_many(r: &mut Reader, n: usize) -> Result<Vec<Self>, Error> {
        let mut v = Vec::with_capacity(n.min(1 << 20));
        for _ in 0..n {
            v.push(Self::get(r)?);
        }
        Ok(v)
    }
}

/// Writes `v` whole.
pub fn to_vec<T: Snap>(v: &T) -> Vec<u8> {
    let mut w = Vec::new();
    v.put(&mut w);
    w
}

/// Reads a `T` from all of `b`.
pub fn from_slice<T: Snap>(b: &[u8]) -> Result<T, Error> {
    let mut r = Reader::new(b);
    let v = T::get(&mut r)?;
    if r.pos != b.len() {
        return Err(Error::new(format!("{} bytes left over", b.len() - r.pos)));
    }
    Ok(v)
}

pub fn put_u64(w: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            w.push(b);
            return;
        }
        w.push(b | 0x80);
    }
}

pub fn get_u64(r: &mut Reader) -> Result<u64, Error> {
    // Nearly every number is at hand whole: up to 28 bits of it are put together without
    // 64-bit steps (the Vita's processor is a 32-bit one).
    if let Some(&[a, b, c, d]) = r.at_hand().first_chunk::<4>() {
        let mut v = (a & 0x7f) as u32;
        let mut n = 1;
        let mut last = a;
        for (k, x) in [b, c, d].into_iter().enumerate() {
            if last & 0x80 == 0 {
                break;
            }
            v |= ((x & 0x7f) as u32) << (7 * (k + 1));
            n += 1;
            last = x;
        }
        if last & 0x80 == 0 {
            r.pos += n;
            return Ok(v as u64);
        }
    }
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let b = r.byte()?;
        if shift >= 64 {
            return Err(Error::new("varint too long"));
        }
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
    }
}

pub fn put_len(w: &mut Vec<u8>, n: usize) {
    put_u64(w, n as u64);
}

pub fn get_len(r: &mut Reader) -> Result<usize, Error> {
    let n = get_u64(r)?;
    usize::try_from(n).map_err(|_| Error::new("length too large"))
}

macro_rules! unsigned {
    ($($t:ty),*) => {$(
        impl Snap for $t {
            fn put(&self, w: &mut Vec<u8>) { put_u64(w, *self as u64) }
            fn get(r: &mut Reader) -> Result<Self, Error> {
                let v = get_u64(r)?;
                <$t>::try_from(v).map_err(|_| Error::new(concat!("out of range for ", stringify!($t))))
            }
            fn shape(_: &mut Shapes) -> Shape { Shape::Uint }
        }
    )*};
}
unsigned!(u16, u32, u64, usize);

macro_rules! signed {
    ($($t:ty),*) => {$(
        impl Snap for $t {
            fn put(&self, w: &mut Vec<u8>) {
                let v = *self as i64;
                put_u64(w, ((v << 1) ^ (v >> 63)) as u64)
            }
            fn get(r: &mut Reader) -> Result<Self, Error> {
                let u = get_u64(r)?;
                let v = ((u >> 1) as i64) ^ -((u & 1) as i64);
                <$t>::try_from(v).map_err(|_| Error::new(concat!("out of range for ", stringify!($t))))
            }
            fn shape(_: &mut Shapes) -> Shape { Shape::Int }
        }
    )*};
}
signed!(i16, i32, i64, isize);

impl Snap for u8 {
    fn put(&self, w: &mut Vec<u8>) {
        w.push(*self)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        r.byte()
    }
    fn get_many(r: &mut Reader, n: usize) -> Result<Vec<u8>, Error> {
        Ok(r.take(n)?.to_vec())
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::U8
    }
}

impl Snap for i8 {
    fn put(&self, w: &mut Vec<u8>) {
        w.push(*self as u8)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(r.byte()? as i8)
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::I8
    }
}

impl Snap for u128 {
    fn put(&self, w: &mut Vec<u8>) {
        w.extend_from_slice(&self.to_le_bytes())
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(u128::from_le_bytes(r.take(16)?.try_into().unwrap()))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::U128
    }
}

impl Snap for bool {
    fn put(&self, w: &mut Vec<u8>) {
        w.push(*self as u8)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(r.byte()? != 0)
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Bool
    }
}

impl Snap for f32 {
    fn put(&self, w: &mut Vec<u8>) {
        w.extend_from_slice(&self.to_le_bytes())
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(f32::from_le_bytes(r.take(4)?.try_into().unwrap()))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::F32
    }
}

impl Snap for f64 {
    fn put(&self, w: &mut Vec<u8>) {
        w.extend_from_slice(&self.to_le_bytes())
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(f64::from_le_bytes(r.take(8)?.try_into().unwrap()))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::F64
    }
}

impl Snap for char {
    fn put(&self, w: &mut Vec<u8>) {
        put_u64(w, *self as u64)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        char::from_u32(get_u64(r)? as u32).ok_or_else(|| Error::new("bad char"))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Char
    }
}

impl Snap for () {
    fn put(&self, _: &mut Vec<u8>) {}
    fn get(_: &mut Reader) -> Result<Self, Error> {
        Ok(())
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Unit
    }
}

impl Snap for String {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        w.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let n = get_len(r)?;
        String::from_utf8(r.take(n)?.to_vec()).map_err(|_| Error::new("bad UTF-8"))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

impl Snap for Box<str> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        w.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(String::get(r)?.into_boxed_str())
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

impl Snap for Arc<str> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        w.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Arc::from(String::get(r)?))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

impl Snap for Rc<str> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        w.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Rc::from(String::get(r)?))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

/// Static strings (labels a program writes into its data): read back interned, each text
/// leaked once for the program's life.
impl Snap for &'static str {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        w.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        static TEXTS: std::sync::Mutex<Option<HashSet<&'static str>>> = std::sync::Mutex::new(None);
        let s = String::get(r)?;
        let mut t = TEXTS.lock().unwrap_or_else(|p| p.into_inner());
        let set = t.get_or_insert_with(HashSet::new);
        if let Some(&k) = set.get(s.as_str()) {
            return Ok(k);
        }
        let k: &'static str = Box::leak(s.into_boxed_str());
        set.insert(k);
        Ok(k)
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

impl Snap for std::path::PathBuf {
    fn put(&self, w: &mut Vec<u8>) {
        self.to_string_lossy().to_string().put(w)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(std::path::PathBuf::from(String::get(r)?))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

impl<T: Snap> Snap for Option<T> {
    fn put(&self, w: &mut Vec<u8>) {
        match self {
            None => w.push(0),
            Some(v) => {
                w.push(1);
                v.put(w);
            }
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(match r.byte()? {
            0 => None,
            _ => Some(T::get(r)?),
        })
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.maybe::<T>()
    }
}

impl<T: Snap, E: Snap> Snap for Result<T, E> {
    fn put(&self, w: &mut Vec<u8>) {
        match self {
            Ok(v) => {
                w.push(0);
                v.put(w);
            }
            Err(e) => {
                w.push(1);
                e.put(w);
            }
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(match r.byte()? {
            0 => Ok(T::get(r)?),
            _ => Err(E::get(r)?),
        })
    }
    fn shape(s: &mut Shapes) -> Shape {
        let (ok, err) = (T::shape(s), E::shape(s)); s.either(ok, err)
    }
}

impl<T: Snap> Snap for Box<T> {
    fn put(&self, w: &mut Vec<u8>) {
        (**self).put(w)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Box::new(T::get(r)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        T::shape(s)
    }
}

impl<T: Snap> Snap for Arc<T> {
    fn put(&self, w: &mut Vec<u8>) {
        (**self).put(w)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Arc::new(T::get(r)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        T::shape(s)
    }
}

impl<T: Snap> Snap for Rc<T> {
    fn put(&self, w: &mut Vec<u8>) {
        (**self).put(w)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Rc::new(T::get(r)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        T::shape(s)
    }
}

impl<T: Snap> Snap for Arc<[T]> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        for v in self.iter() {
            v.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Vec::<T>::get(r)?.into())
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<T>()
    }
}

impl<T: Snap> Snap for Box<[T]> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        for v in self.iter() {
            v.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Vec::<T>::get(r)?.into_boxed_slice())
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<T>()
    }
}

impl<T: Snap> Snap for Vec<T> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        for v in self {
            v.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let n = get_len(r)?;
        T::get_many(r, n)
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<T>()
    }
}

impl<T: Snap> Snap for VecDeque<T> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        for v in self {
            v.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(Vec::<T>::get(r)?.into())
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<T>()
    }
}

impl<T: Snap, const N: usize> Snap for [T; N] {
    fn put(&self, w: &mut Vec<u8>) {
        for v in self {
            v.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        // Without a block on the way: a placed reference holds three such.
        let mut failed = None;
        let v: [Option<T>; N] = std::array::from_fn(|_| if failed.is_some() { None } else { T::get(r).map_err(|e| failed = Some(e)).ok() });
        match failed {
            Some(e) => Err(e),
            None => Ok(v.map(|x| x.expect("read above"))),
        }
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.array::<T>(N)
    }
}

impl<K: Snap + Eq + Hash, V: Snap, S: BuildHasher + Default> Snap for HashMap<K, V, S> {
    fn put(&self, w: &mut Vec<u8>) {
        put_unordered(w, self.len(), self.iter(), |v, w| v.put(w));
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let n = get_len(r)?;
        let mut m = HashMap::with_capacity_and_hasher(n.min(1 << 20), S::default());
        for _ in 0..n {
            let k = K::get(r)?;
            m.insert(k, V::get(r)?);
        }
        Ok(m)
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.pairs::<K, V>()
    }
}

impl<K: Snap + Eq + Hash, S: BuildHasher + Default> Snap for HashSet<K, S> {
    fn put(&self, w: &mut Vec<u8>) {
        put_unordered(w, self.len(), self.iter().map(|k| (k, ())), |(), _| ());
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let n = get_len(r)?;
        let mut m = HashSet::with_capacity_and_hasher(n.min(1 << 20), S::default());
        for _ in 0..n {
            m.insert(K::get(r)?);
        }
        Ok(m)
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<K>()
    }
}

impl<K: Snap + Ord, V: Snap> Snap for BTreeMap<K, V> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        for (k, v) in self {
            k.put(w);
            v.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        // Built in bulk, not by inserting entry by entry: inserting keys in order leaves
        // each node about half full, so a large map held nearly twice its entries' bytes
        // (the placed references: 55.6 MiB for 30 MiB of entries, measured 2026-12-02 with
        // newvitas nvv-snapsize). A repeated key keeps its last value, as inserting did.
        let n = get_len(r)?;
        let mut v = Vec::with_capacity(n.min(1 << 20));
        for _ in 0..n {
            let k = K::get(r)?;
            v.push((k, V::get(r)?));
        }
        Ok(v.into_iter().collect())
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.pairs::<K, V>()
    }
}

impl<K: Snap + Ord> Snap for BTreeSet<K> {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        for k in self {
            k.put(w);
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        // In bulk, as BTreeMap's.
        let n = get_len(r)?;
        let mut v = Vec::with_capacity(n.min(1 << 20));
        for _ in 0..n {
            v.push(K::get(r)?);
        }
        Ok(v.into_iter().collect())
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<K>()
    }
}

impl<T: Snap> Snap for std::ops::Range<T> {
    fn put(&self, w: &mut Vec<u8>) {
        self.start.put(w);
        self.end.put(w);
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(T::get(r)?..T::get(r)?)
    }
    fn shape(s: &mut Shapes) -> Shape {
        <(T, T)>::shape(s)
    }
}

impl<T: Snap> Snap for std::ops::RangeInclusive<T> {
    fn put(&self, w: &mut Vec<u8>) {
        self.start().put(w);
        self.end().put(w);
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(T::get(r)?..=T::get(r)?)
    }
    fn shape(s: &mut Shapes) -> Shape {
        <(T, T)>::shape(s)
    }
}

impl Snap for std::time::Duration {
    fn put(&self, w: &mut Vec<u8>) {
        self.as_secs().put(w);
        self.subsec_nanos().put(w);
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(std::time::Duration::new(u64::get(r)?, u32::get(r)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        <(u64, u32)>::shape(s)
    }
}

/// JSON values (kept as text).
impl Snap for serde_json::Value {
    fn put(&self, w: &mut Vec<u8>) {
        self.to_string().put(w)
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        serde_json::from_str(&String::get(r)?).map_err(|e| Error::new(e.to_string()))
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Text
    }
}

/// Shared byte buffers (record data): written out, read back as a buffer of their own.
impl Snap for bytes::Bytes {
    fn put(&self, w: &mut Vec<u8>) {
        put_len(w, self.len());
        w.extend_from_slice(self);
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let n = get_len(r)?;
        Ok(bytes::Bytes::copy_from_slice(r.take(n)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.many::<u8>()
    }
}

/// A value worked out once: written when it was, read back set.
impl<T: Snap> Snap for std::sync::OnceLock<T> {
    fn put(&self, w: &mut Vec<u8>) {
        match self.get() {
            None => w.push(0),
            Some(v) => {
                w.push(1);
                v.put(w);
            }
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let c = std::sync::OnceLock::new();
        if let Some(v) = Option::<T>::get(r)? {
            let _ = c.set(v);
        }
        Ok(c)
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.maybe::<T>()
    }
}

/// A value behind a lock (a cache filled as the game runs): written as it is now.
impl<T: Snap> Snap for std::sync::RwLock<T> {
    fn put(&self, w: &mut Vec<u8>) {
        self.read().unwrap_or_else(|p| p.into_inner()).put(w);
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(std::sync::RwLock::new(T::get(r)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        T::shape(s)
    }
}

impl<T: Snap> Snap for std::sync::Mutex<T> {
    fn put(&self, w: &mut Vec<u8>) {
        self.lock().unwrap_or_else(|p| p.into_inner()).put(w);
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        Ok(std::sync::Mutex::new(T::get(r)?))
    }
    fn shape(s: &mut Shapes) -> Shape {
        T::shape(s)
    }
}

impl<T: Snap> Snap for std::cell::OnceCell<T> {
    fn put(&self, w: &mut Vec<u8>) {
        match self.get() {
            None => w.push(0),
            Some(v) => {
                w.push(1);
                v.put(w);
            }
        }
    }
    fn get(r: &mut Reader) -> Result<Self, Error> {
        let c = std::cell::OnceCell::new();
        if let Some(v) = Option::<T>::get(r)? {
            let _ = c.set(v);
        }
        Ok(c)
    }
    fn shape(s: &mut Shapes) -> Shape {
        s.maybe::<T>()
    }
}

impl<T> Snap for std::marker::PhantomData<T> {
    fn put(&self, _: &mut Vec<u8>) {}
    fn get(_: &mut Reader) -> Result<Self, Error> {
        Ok(std::marker::PhantomData)
    }
    fn shape(_: &mut Shapes) -> Shape {
        Shape::Unit
    }
}

macro_rules! tuples {
    ($(($($n:tt $t:ident),*)),*) => {$(
        impl<$($t: Snap),*> Snap for ($($t,)*) {
            fn put(&self, w: &mut Vec<u8>) { $( self.$n.put(w); )* }
            fn get(r: &mut Reader) -> Result<Self, Error> { Ok(($($t::get(r)?,)*)) }
            fn shape(s: &mut Shapes) -> Shape { let of = vec![$($t::shape(s)),*]; s.tuple(of) }
        }
    )*};
}
tuples!((0 A), (0 A, 1 B), (0 A, 1 B, 2 C), (0 A, 1 B, 2 C, 3 D), (0 A, 1 B, 2 C, 3 D, 4 E), (0 A, 1 B, 2 C, 3 D, 4 E, 5 F), (0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G), (0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H));

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Snap, Debug, PartialEq, Clone)]
    struct Named {
        a: u32,
        b: Option<String>,
        c: Vec<(i16, f32)>,
        d: BTreeMap<u32, Arc<str>>,
    }

    #[derive(Snap, Debug, PartialEq, Clone)]
    enum E<T> {
        Unit,
        Tuple(T, i64),
        Named { x: bool, y: Box<E<T>> },
    }

    #[test]
    fn round_trips() {
        let mut d = BTreeMap::new();
        d.insert(7, Arc::from("seven"));
        let n = Named { a: 300, b: Some("é".into()), c: vec![(-5, 1.5), (i16::MIN, -0.0)], d };
        assert_eq!(from_slice::<Named>(&to_vec(&n)).unwrap(), n);
        let e = E::Named { x: true, y: Box::new(E::Tuple(n.clone(), -1)) };
        assert_eq!(from_slice::<E<Named>>(&to_vec(&e)).unwrap(), e);
        assert_eq!(from_slice::<E<u8>>(&to_vec(&E::<u8>::Unit)).unwrap(), E::Unit);
        let mut h: HashMap<String, Vec<u64>> = HashMap::new();
        h.insert("x".into(), vec![u64::MAX, 0]);
        assert_eq!(from_slice::<HashMap<String, Vec<u64>>>(&to_vec(&h)).unwrap(), h);
    }

    #[test]
    fn a_map_in_order_gives_the_same_bytes_whatever_its_hashes() {
        sorted(true);
        let make = || (0..500u32).map(|k| (k * 7, vec![k])).collect::<HashMap<u32, Vec<u32>>>();
        let set = || (0..500u32).map(|k| format!("{k}")).collect::<HashSet<String>>();
        assert_eq!(to_vec(&make()), to_vec(&make()));
        assert_eq!(to_vec(&set()), to_vec(&set()));
        assert_eq!(from_slice::<HashMap<u32, Vec<u32>>>(&to_vec(&make())).unwrap(), make());
        assert_eq!(from_slice::<HashSet<String>>(&to_vec(&set())).unwrap(), set());
        sorted(false);
    }

    #[test]
    fn a_stream_reads_like_a_slice() {
        let v: Vec<(String, Vec<u32>)> = (0..5000).map(|k| (format!("item {k}"), (0..k % 40).collect())).collect();
        let b = to_vec(&v);
        // A stream that hands out at most 7 bytes a read (the window refills across items).
        struct Trickle<'a>(&'a [u8]);
        impl std::io::Read for Trickle<'_> {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                let n = out.len().min(7).min(self.0.len());
                out[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        assert_eq!(from_reader::<Vec<(String, Vec<u32>)>>(Trickle(&b)).unwrap(), v);
        let mut extra = b.clone();
        extra.push(0);
        assert!(from_reader::<Vec<(String, Vec<u32>)>>(&extra[..]).is_err());
    }

    #[test]
    fn small_numbers_take_one_byte() {
        assert_eq!(to_vec(&5u32).len(), 1);
        assert_eq!(to_vec(&-3i32).len(), 1);
        assert!(from_slice::<u8>(&[]).is_err());
    }

    /// Every length of number, at every distance from a piece's end, and cut short.
    #[test]
    fn numbers_read_the_same_however_the_stream_is_cut() {
        struct Cut<'a>(&'a [u8], usize);
        impl std::io::Read for Cut<'_> {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                let n = out.len().min(self.1).min(self.0.len());
                out[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let v: Vec<u64> = (0..64).flat_map(|k| [1u64 << k, (1u64 << k) - 1, !0 >> k, 0x5555_5555_5555_5555 >> k]).collect();
        let b = to_vec(&v);
        assert_eq!(from_slice::<Vec<u64>>(&b).unwrap(), v);
        for cut in 1..24 {
            assert_eq!(from_reader::<Vec<u64>>(Cut(&b, cut)).unwrap(), v);
        }
        for end in 0..b.len() {
            assert!(from_slice::<Vec<u64>>(&b[..end]).is_err() && from_reader::<Vec<u64>>(Cut(&b[..end], 5)).is_err(), "{end}");
        }
        assert!(from_slice::<u64>(&[0x80; 12]).is_err());
        assert!(from_slice::<u32>(&to_vec(&(1u64 << 32))).is_err());
        assert!(from_slice::<[u16; 3]>(&to_vec(&vec![1u16; 2])[1..]).is_err());
    }

    #[test]
    fn a_shared_text_is_kept_once() {
        let names: Vec<String> = (0..40).map(|k| format!("plugin {}", k % 3)).collect();
        let b: Vec<u8> = names.iter().flat_map(to_vec).collect();
        let mut r = Reader::new(&b);
        let read: Vec<Arc<str>> = names.iter().map(|_| r.shared().unwrap()).collect();
        assert!(r.at_end() && read.iter().zip(&names).all(|(a, b)| **a == **b));
        assert!(Arc::ptr_eq(&read[0], &read[39]));
    }
}
